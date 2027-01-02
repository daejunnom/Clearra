//! Portable local frontier, not a certificate. Never serialize compute
//! permits, negative caches, worker IDs or machine-sized struct layouts.
use super::*;
use std::{fs, io::Write, path::Path};

mod hybrid;
pub use hybrid::{Bfs, Branch, Hybrid};

const HEADER: &[u8] = concat!("NAGA/DFS3/", env!("CARGO_PKG_VERSION"),
    "/SRS+Sonic1/P7-IOTSZJL-lex1/40\n").as_bytes();
const CURRENT: &[u8] = concat!("NAGA/FIELD-DFS2/", env!("CARGO_PKG_VERSION"),
    "/SRS+Sonic1/P7-IOTSZJL-lex1/40\n").as_bytes();
const FIELD_HEADER: &[u8] = concat!("NAGA/FIELD-DFS1/", env!("CARGO_PKG_VERSION"),
    "/SRS+Sonic1/P7-IOTSZJL-lex1/40\n").as_bytes();
type R<T> = Result<T, String>;

/// Keep the previous complete file if writing or renaming the sibling fails.
pub fn save_atomic(path: &Path, data: &[u8]) -> R<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.partial", std::process::id()));
    let temp = Path::new(&name);
    let mut file = fs::OpenOptions::new().write(true).create_new(true)
        .open(temp).map_err(|e| format!("create {}: {e}", temp.display()))?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)?;
        #[cfg(unix)]
        fs::File::open(path.parent().filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")))?.sync_all()?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(temp);
        return Err(format!("save {}: {e}", path.display()));
    }
    Ok(())
}

// Accidental damage detection only. Read trusted checkpoints from this tool.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(14695981039346656037, |h, &b| (h ^ u64::from(b)).wrapping_mul(1099511628211))
}

struct Output(Vec<u8>);
impl Output {
    fn n(&mut self, n: usize) {
        self.0.extend_from_slice(&u32::try_from(n).unwrap().to_le_bytes());
    }
    fn board(&mut self, b: &Board) {
        for v in b { self.0.extend_from_slice(&v.to_le_bytes()); }
    }
    fn slots(&mut self, slots: &Slots) {
        for cell in slots {
            self.0.push(cell.is_some() as u8);
            if let Some(c) = cell {
                for &(x, y) in c { self.0.extend([x as u8, y as u8]); }
            }
        }
    }
    fn draft(&mut self, d: &Draft) {
        self.slots(&d.slots);
        let len = d.order.0.iter().take_while(|&&n| n != 0).count();
        self.n(len);
        for i in &d.order.0[..len] {
            self.0.extend(i.to_le_bytes());
        }
    }

    fn state(&mut self, s: &State) {
        self.draft(&s.draft);
        self.n(s.used);
        self.0.extend(s.queue.map(|p| p as u8));
        self.0.push(s.supply.hold_empty as u8);
    }

    fn span(&mut self, span: &Span) -> R<()> {
        let g = span.work.as_ref().ok_or("cannot save a leased interval")?;
        self.n(usize::from(!g.goals.is_empty()));
        self.n(span.next_exit);
        self.n(usize::from(span.hit.is_some()));
        if let Some(hit) = &span.hit { self.draft(&Draft { slots: hit.plan.slots, ..Draft::default() }); }
        self.n(g.stack.len());
        for task in &g.stack {
            match task {
                Task::Probe(d) => { self.n(0); self.draft(d); }
                Task::Visit(s) => { self.n(1); self.state(s); }
                Task::Next(s, pending, offset) => {
                    self.n(2);
                    self.state(s);
                    self.n(*offset);
                    self.n(pending.len());
                }
            }
        }
        Ok(())
    }
}

struct Input<'a>(&'a [u8]);
impl Input<'_> {
    fn bytes<const N: usize>(&mut self) -> R<[u8; N]> {
        let (bytes, tail) = self.0.split_at_checked(N).ok_or("short checkpoint")?;
        self.0 = tail;
        Ok(bytes.try_into().unwrap())
    }
    fn n(&mut self, max: usize) -> R<usize> {
        let n = u32::from_le_bytes(self.bytes()?) as usize;
        if n > max { return Err("value outside checkpoint range".into()) }
        Ok(n)
    }
    fn mode(&mut self) -> R<Modes> {
        Ok([Modes::Empty, Modes::Held, Modes::Both][self.n(2)?])
    }
    fn board(&mut self) -> R<Board> {
        let mut b = [0; HEIGHT];
        for row in &mut b { *row = u16::from_le_bytes(self.bytes()?); }
        validate_board(&b)?;
        Ok(b)
    }
    fn slots(&mut self) -> R<Slots> {
        let mut slots = [None; KINDS];
        for slot in &mut slots {
            match self.bytes()? {
                [0] => (),
                [1] => {
                    let mut cells = [(0, 0); 4];
                    for c in &mut cells {
                        let [x, y] = self.bytes()?;
                        *c = (x as i8, y as i8);
                    }
                    *slot = Some(cells);
                }
                _ => return Err("unknown slot".into()),
            }
        }
        Ok(slots)
    }

    fn draft(&mut self, g: &mut Generator) -> R<Draft> {
        let p = Plan { slots: self.slots()?, ..g.template };
        bag::validate(&p, true)?;
        let mut d = Draft::default();
        let len = self.n(d.order.0.len())?;
        for n in &mut d.order.0[..len] {
            *n = u16::from_le_bytes(self.bytes()?);
        }
        d.taken[..HEIGHT].copy_from_slice(&p.start);
        for i in 0..KINDS {
            if g.template.slots[i].is_some() && p.slots[i] != g.template.slots[i]
                && (g.fields.is_none() || p.slots[i].is_some()) {
                return Err("checkpoint changed pinned cells".into());
            }
            if let Some(cells) = p.slots[i] {
                d.put(i, cells);
                if g.fields.is_some() {
                    d.prefix.known |= 1 << i;
                } else if !d.prefix.add(&p, i, g.root.as_ref().ok_or("missing openings")?, &mut g.cache) {
                    return Err("invalid checkpoint opening".into());
                }
            }
        }
        Ok(d)
    }

    fn state(&mut self, g: &mut Generator) -> R<State> {
        let draft = self.draft(g)?;
        let used = self.n(ALL - 1)?;
        let queue = self.bytes::<KINDS>()?.map(usize::from);
        let mut sorted = queue;
        sorted.sort_unstable();
        if sorted != std::array::from_fn(|i| i) { return Err("invalid checkpoint supply".into()) }
        let empty = self.bytes::<1>()? == [1];
        let count = used.count_ones() as usize + usize::from(!empty);
        let drawn = queue[..count].iter().fold(0usize, |m, p| m | (1 << p));
        if used & !drawn != 0 || used & !draft.prefix.known != 0 {
            return Err("checkpoint cursor mismatch".into());
        }
        let mut supply = direct::initial(&queue.map(kind), E);
        supply.cursor = count as u16;
        supply.hold_empty = empty;
        supply.hold_piece = (!empty).then(|| kind((drawn ^ used).trailing_zeros() as usize));
        let plan = Plan { slots: draft.slots, ..g.template };
        let pos = Position::subset(&plan, used).ok_or("invalid checkpoint position")?;
        Ok(State { draft, pos, used, queue, supply })
    }

    fn span(&mut self, f: &Frame, pins: Slots, id: u64, root: &mut Option<Arc<Openings>>, fields: bool, legacy: bool) -> R<Span> {
        let fresh = self.n(1)? == 1;
        let next_exit = self.n(2)?;
        let mut g = Generator::new(f.at.board, pins, f.at.progress, f.at.entry, Some(f.line))?;
        g.legacy = legacy;
        if fields { g.fields = Some(Arc::default()); }
        if !fresh {
            g.goals.clear();
            g.root = Some(Arc::clone(root.get_or_insert_with(|| {
                Arc::new(Openings::new(f.at.board, pins, &mut g.cache))
            })));
        }
        let hit = if self.n(1)? == 1 {
            let d = self.draft(&mut g)?;
            let c = g.probe(d).ok_or("checkpoint candidate failed revalidation")?;
            Some(Box::new(c))
        } else { None };
        if next_exit > hit.as_ref().map_or(0, |c| c.exits.len()) {
            return Err("invalid next exit".into());
        }
        let len = self.n(128)?;
        if fresh && (hit.is_some() || len > 0) { return Err("invalid initial interval".into()) }
        for _ in 0..len {
            let task = match self.n(2)? {
                0 => Task::Probe(self.draft(&mut g)?),
                1 => Task::Visit(self.state(&mut g)?),
                _ => {
                    let s = self.state(&mut g)?;
                    let offset = self.n(1 << 16)?;
                    let n = self.n(1 << 16)?;
                    let old = g.stack.len();
                    g.expand(s);
                    if n == 0 || g.stack.len() != old + 1 { return Err("empty saved interval".into()) }
                    let Some(Task::Next(_, mut actions, _)) = g.stack.pop() else {
                        return Err("invalid next interval".into());
                    };
                    if offset + n > actions.len() { return Err("invalid saved range".into()) }
                    actions.truncate(offset + n);
                    actions.drain(..offset);
                    Task::Next(s, actions, offset)
                }
            };
            g.stack.push(task);
        }
        g.cache = Cache::default();
        Ok(Span { id, work: Some(Box::new(g)), hit, next_exit })
    }
}

impl Search {
    pub fn snapshot(&self) -> R<Vec<u8>> {
        let mut o = Output(if !self.fields { HEADER } else if self.legacy { FIELD_HEADER } else { CURRENT }.to_vec());
        let root = self.frames.first().ok_or("exhausted search has no pending frontier")?;
        o.n(root.at.progress);
        o.n(root.at.entry as usize);
        o.0.extend_from_slice(&self.metrics.steps.to_le_bytes());
        o.n(self.guides.len());
        for p in &self.guides {
            o.board(&p.start);
            o.slots(&p.slots);
            o.n(p.lines);
        }
        o.n(self.frames.len());
        for f in &self.frames {
            o.board(&f.at.board);
            o.n(f.at.progress);
            o.n(f.at.entry as usize);
            o.n(f.remaining as usize);
            o.n(f.line);
            o.n(f.spans.len());
            for span in &f.spans { o.span(span)?; }
        }
        let sum = checksum(&o.0);
        o.0.extend_from_slice(&sum.to_le_bytes());
        Ok(o.0)
    }

    pub fn save(&self, path: &Path) -> R<()> {
        save_atomic(path, &self.snapshot()?)
    }

    pub fn restore(data: &[u8]) -> R<Self> {
        let (payload, check) = data.split_at_checked(data.len().saturating_sub(8)).ok_or("short header")?;
        if check != checksum(payload).to_le_bytes() { return Err("checkpoint checksum mismatch".into()) }
        let legacy = payload.starts_with(FIELD_HEADER);
        let fields = legacy || payload.starts_with(CURRENT);
        let mut r = Input(payload.strip_prefix(if legacy { FIELD_HEADER } else if fields { CURRENT } else { HEADER }).ok_or("incompatible checkpoint version")?);
        let progress = r.n(GOAL - 1)?;
        let entry = r.mode()?;
        let steps = u64::from_le_bytes(r.bytes()?);
        let mut guides = Vec::new();
        for _ in 0..r.n(GOAL)? {
            guides.push(Plan { start: r.board()?, slots: r.slots()?, progress: 0, lines: r.n(3)? });
        }
        let mut s = Self::new(progress, entry, guides)?;
        s.fields = fields;
        s.legacy = legacy;
        s.metrics.steps = steps;
        let mut at = s.frames.remove(0).at;
        let depth = r.n(GOAL)?;
        if depth == 0 { return Err("missing root".into()) }
        for level in 0..depth {
            let actual = Boundary { board: r.board()?, progress: r.n(GOAL - 1)?, entry: r.mode()? };
            if actual != at || s.guides.get(level).is_some_and(|g| g.start != at.board) {
                return Err("checkpoint boundary mismatch".into());
            }
            let mut f = Frame::new(at, s.guides.get(level).map_or(0, |p| p.lines));
            let remaining = r.n(7)? as u8;
            f.line = r.n(3)?;
            if remaining & !f.remaining != 0 || (f.line != 0 && f.remaining & (1 << (f.line - 1)) == 0) {
                return Err("invalid line cursor".into());
            }
            f.remaining = remaining;
            let pins = s.guides.get(level).map_or([None; KINDS], |p| p.slots);
            let mut root = None;
            let prior = Arc::new(Mutex::new(Prior::default()));
            let memo = Arc::new(field::Memo::default());
            for _ in 0..r.n(r.0.len())? {
                s.serial += 1;
                let mut part = r.span(&f, pins, s.serial, &mut root, fields, legacy)?;
                let work = part.work.as_mut().unwrap();
                if fields { work.fields = Some(Arc::clone(&memo)); }
                else { work.shared = Some(Arc::clone(&prior)); }
                f.spans.push(part);
            }
            f.root = root;
            if level + 1 < depth {
                let head = f.spans.first().ok_or("missing parent")?;
                let c = head.hit.as_ref().ok_or("missing parent plan")?;
                let exit = head.next_exit.checked_sub(1).ok_or("missing exit")?;
                at = Boundary {
                    board: c.end_board.ok_or("terminal parent")?,
                    progress: c.plan.progress + c.plan.lines,
                    entry: *c.exits.get(exit).ok_or("invalid exit")?,
                };
            }
            s.metrics.deepest = s.metrics.deepest.max(f.at.progress);
            s.frames.push(f);
        }
        if !r.0.is_empty() { return Err("trailing checkpoint data".into()) }
        Ok(s)
    }
}

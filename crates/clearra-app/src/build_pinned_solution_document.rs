//! Required drawings are constraints on a separately regenerated source, not a
//! target document or a replacement candidate family. Mirrored drawings may
//! occupy different cells; exact membership is still owned by BuildCoverV2.

use clearra_core_domain::{
    board::standard_pc_board::Board256Mask,
    solution::{ExtendedTilingSolutionKey, StandardBoard64ColoredTilingIdentity},
};

use crate::{
    build_solution_document::decode_colored_pages, BuildSolutionDocumentError, FieldDocumentFormat,
};

/// Drawing identity ignores empty padding and placement boundaries. The
/// original key and its height stay with the regenerated source and hash.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct BuildPinnedDrawing {
    initial: Board256Mask,
    pieces: [Board256Mask; 7],
}

impl From<StandardBoard64ColoredTilingIdentity> for BuildPinnedDrawing {
    fn from(value: StandardBoard64ColoredTilingIdentity) -> Self {
        let (initial, pieces) = crate::PcPinnedDrawing::from(value).build_masks();
        Self { initial, pieces }
    }
}

impl BuildPinnedDrawing {
    pub(crate) fn from_extended(key: ExtendedTilingSolutionKey<'_>) -> Self {
        let mut pieces = [Board256Mask::EMPTY; 7];
        for placement in key.placements() {
            let cells =
                &mut pieces[crate::pc_pinned_solution_document::piece_index(placement.piece())];
            *cells = cells.union(placement.cells());
        }
        Self {
            initial: key.initial_board(),
            pieces,
        }
    }

    pub(crate) fn compact(self) -> Option<StandardBoard64ColoredTilingIdentity> {
        if !self.initial.fits_cell_count(60).ok()?
            || self
                .pieces
                .iter()
                .any(|cells| !cells.fits_cell_count(60).unwrap_or(false))
        {
            return None;
        }
        StandardBoard64ColoredTilingIdentity::from_piece_masks(
            self.initial.words()[0],
            self.pieces.map(|mask| mask.words()[0]),
        )
        .ok()
    }

    fn area(&self) -> u32 {
        self.pieces.iter().map(|mask| mask.count_ones()).sum()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildPinnedSolutionDocument {
    identities: Vec<StandardBoard64ColoredTilingIdentity>,
}

impl BuildPinnedSolutionDocument {
    /// Full-height selection pages use the shared CTK3/Fumen reader.
    /// Static supplied Build targets keep their independent 6-row contract.
    pub fn decode_drawings(
        format: FieldDocumentFormat,
        source: &str,
    ) -> Result<Vec<BuildPinnedDrawing>, BuildSolutionDocumentError> {
        let pages = crate::PcPinnedSolutionDocument::decode_pages(format, source)
            .map_err(|_| BuildSolutionDocumentError::DecodeFailed)?;
        let mut drawings = pages
            .into_iter()
            .map(|page| {
                let (initial, pieces) = page.build_masks();
                BuildPinnedDrawing { initial, pieces }
            })
            .collect::<Vec<_>>();
        let first = drawings
            .first()
            .ok_or(BuildSolutionDocumentError::EmptyDocument)?;
        let area = first.area();
        for drawing in &drawings {
            if drawing.initial != first.initial {
                return Err(BuildSolutionDocumentError::InitialBoardDiffers);
            }
            if drawing.area() != area {
                return Err(BuildSolutionDocumentError::TargetAreaDiffers);
            }
        }
        drawings.sort_unstable();
        drawings.dedup();
        Ok(drawings)
    }

    pub fn decode(
        format: FieldDocumentFormat,
        source: &str,
    ) -> Result<Self, BuildSolutionDocumentError> {
        let (_, _, _, mut identities) = decode_colored_pages(format, source)?;
        let first = identities
            .first()
            .ok_or(BuildSolutionDocumentError::EmptyDocument)?;
        let initial = first.initial_board_mask();
        let pieces = first.placement_count();
        if pieces == 0 {
            return Err(BuildSolutionDocumentError::TargetEmpty);
        }
        for identity in &identities {
            if identity.initial_board_mask() != initial {
                return Err(BuildSolutionDocumentError::InitialBoardDiffers);
            }
            if identity.placement_count() != pieces {
                return Err(BuildSolutionDocumentError::TargetAreaDiffers);
            }
        }
        // Decoder construction checked width, height, garbage, colored area and
        // disjointness. Do not infer legal placements or coverage here: the full
        // producer must resolve every drawing to exactly one accepted identity.
        identities.sort_unstable();
        identities.dedup();
        Ok(Self { identities })
    }

    pub fn into_identities(self) -> Vec<StandardBoard64ColoredTilingIdentity> {
        self.identities
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BuildSolutionDocument;
    use clearra_ctk3::{encode_ctk3, Ctk3Color, Ctk3Document, Ctk3Page, Ctk3Piece};
    use fumen::{CellColor, Fumen, Page};

    fn page(mask: u64, initial: u64) -> Ctk3Page {
        Ctk3Page::new(
            1,
            (0..10)
                .map(|x| {
                    let bit = 1_u64 << x;
                    if initial & bit != 0 {
                        Ctk3Color::Gray
                    } else if mask & bit != 0 {
                        Ctk3Color::Piece(Ctk3Piece::I)
                    } else {
                        Ctk3Color::Empty
                    }
                })
                .collect(),
        )
    }

    #[test]
    fn build_drawing_matches_at_full_height_without_truncating_any_word() {
        let mut cells = vec![Ctk3Color::Empty; 240];
        cells[183] = Ctk3Color::Gray;
        cells[236..240].fill(Ctk3Color::Piece(Ctk3Piece::I));
        let source = encode_ctk3(&Ctk3Document::new(10, vec![Ctk3Page::new(24, cells)])).unwrap();
        let drawings =
            BuildPinnedSolutionDocument::decode_drawings(FieldDocumentFormat::Ctk3, &source)
                .unwrap();
        let key = |high_initial: u64, high_piece: u64| {
            let raw = format!("ctk2|height=24|initial={:016x}{high_initial:016x}{:032x}|placements=I:{high_piece:016x}{:048x}", 0, 0, 0);
            BuildPinnedDrawing::from_extended(
                ExtendedTilingSolutionKey::parse_canonical(&raw).unwrap(),
            )
        };
        assert_eq!(drawings, [key(1 << 55, 15 << 44)]);
        assert_ne!(drawings[0], key(0, 15 << 44));
        assert_ne!(drawings[0], key(1 << 55, 15 << 40));
    }

    #[test]
    fn mirrored_pins_are_not_a_single_target_document() {
        let source = encode_ctk3(&Ctk3Document::new(
            10,
            vec![page(0xf, 0), page(0x3c0, 0), page(0xf, 0)],
        ))
        .unwrap();
        let identities = BuildPinnedSolutionDocument::decode(FieldDocumentFormat::Ctk3, &source)
            .unwrap()
            .into_identities();
        assert_eq!(identities.len(), 2);
        let drawings =
            BuildPinnedSolutionDocument::decode_drawings(FieldDocumentFormat::Ctk3, &source)
                .unwrap();
        assert_eq!(
            drawings,
            identities
                .iter()
                .copied()
                .map(BuildPinnedDrawing::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(identities[0].piece_masks()[0], 0xf);
        assert_eq!(identities[1].piece_masks()[0], 0x3c0);
        // Normal target-search semantics are not relaxed to admit these pages.
        assert_eq!(
            BuildSolutionDocument::decode(FieldDocumentFormat::Ctk3, &source),
            Err(BuildSolutionDocumentError::TargetMaskDiffers)
        );
        let mut left = Page::default();
        left.field[0][0..4].fill(CellColor::I);
        let mut right = Page::default();
        right.field[0][6..10].fill(CellColor::I);
        let fumen = Fumen {
            pages: vec![left, right],
            guideline: true,
        }
        .encode();
        assert_eq!(
            BuildPinnedSolutionDocument::decode(FieldDocumentFormat::Fumen, &fumen)
                .unwrap()
                .into_identities(),
            identities
        );
    }

    #[test]
    fn pins_keep_initial_board_area_and_wire_validation() {
        for (pages, error) in [
            (
                vec![page(0xf, 0), page(0x3c0, 0x10)],
                BuildSolutionDocumentError::InitialBoardDiffers,
            ),
            (
                vec![page(0xf, 0), page(0xff, 0)],
                BuildSolutionDocumentError::TargetAreaDiffers,
            ),
            (vec![page(0, 0x10)], BuildSolutionDocumentError::TargetEmpty),
            (vec![page(0, 0)], BuildSolutionDocumentError::HeightInvalid),
            (
                vec![page(0x7, 0)],
                BuildSolutionDocumentError::ColoredAreaInvalid,
            ),
        ] {
            let source = encode_ctk3(&Ctk3Document::new(10, pages)).unwrap();
            assert_eq!(
                BuildPinnedSolutionDocument::decode(FieldDocumentFormat::Ctk3, &source),
                Err(error)
            );
        }
        assert!(BuildPinnedSolutionDocument::decode(FieldDocumentFormat::Ctk3, "ctk3_").is_err());
    }
}

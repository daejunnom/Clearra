// SRP rationale: combine one run's advisory queue masks. These messages never
// enter the durable result stream or establish that the search is complete.
export class VerifierCoverageUnion {
  private readonly peers = new Set<{ hintCoverage(): void }>();
  private bitCount = 0;
  private words: DataView | null = null;
  private saturated = false;

  add(peer: { hintCoverage(): void }, wire: ArrayBuffer): void {
    if (this.saturated && this.peers.has(peer)) return;
    if (!(wire instanceof ArrayBuffer) || wire.byteLength < 8) return;
    const view = new DataView(wire);
    const count = view.getUint32(0, true);
    // Match the producer's 64 Mibit snapshot limit before walking the wire.
    if (!count || count > 64 * 1024 * 1024 || (this.bitCount && count !== this.bitCount) ||
        wire.byteLength !== 4 + 4 * Math.ceil(count / 32)) return;
    const last = wire.byteLength - 4;
    const tailMask = 0xffffffff >>> ((-count) & 31);
    if ((view.getUint32(last, true) & ~tailMask) !== 0) return;

    this.peers.add(peer);
    if (this.saturated) {
      peer.hintCoverage();
      return;
    }

    // The worker transferred ownership. Reuse the first wire as the union,
    // with no second bitmap or per-queue iteration on the coordinator.
    this.bitCount = count;
    const union = (this.words ??= view);
    let complete = true;
    for (let offset = 4; offset <= last; offset += 4) {
      const word = (union.getUint32(offset, true) | view.getUint32(offset, true)) >>> 0;
      union.setUint32(offset, word, true);
      if (word !== (offset === last ? tailMask : 0xffffffff)) complete = false;
    }
    if (!complete) return;
    this.words = null;
    this.saturated = true;
    for (const participant of this.peers) participant.hintCoverage();
  }
}

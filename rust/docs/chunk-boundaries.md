# Chunk boundaries (moved from `rust/AGENTS.md`, binds the same)

Missing lookahead at a chunk boundary does not mean end of input. Recovery marks that it looked past
the text (`Recovery::touched`) and waits. Resume when new input can change the reading. An open comment, number, key or word followed by spaces must never force a scan of its full prefix on every feed. Test reader changes on both
`fed` and `ended` corpus surfaces because whole input cannot expose this distinction.

Differential tests must align source termination: compare whole-input recovery with an ended stream, and compare live prefixes only under live-input semantics. An unfinished numeric token can still be waiting in a live view even when EOF recovery can read its spelling.

A stepped call reads whole input up to a reach that grows (`Roots::allow`), so it pauses inside
values too. Such an edge is never inside a character, never resets what a diagnostic may
see (context reads the whole source), and never leaves a resume point that outlives its root.
A work pause must never delimit a token or trigger end-of-input recovery: a token is read whole, and a string waits until its closing quote is within reach (`Recovery::must_pause`).
For an unfinished token, release only the prefix its continuation has stored or already delivered; a lexical cursor alone does not own source. A summary must retain every opening and last-unit probe the shared grammar can read, so releasing spelling cannot change classification.
Corpus inputs are shorter than a production slice, so a slice-edge defect passes every corpus row:
test it with `tests/contract/slice_edges.rs`, which moves the edge to every offset.


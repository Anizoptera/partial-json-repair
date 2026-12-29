# Repaired text in TypeScript

- Returned repair strings must own their backing storage, including selected ranges and no-edit returns. A short projection must not keep unrelated source or splice text alive.
- **A synchronous facade drains resumable projection until `done`.** A work quantum can end before a phase does.
- **Repairs and edits are parallel records.** Repairs use human-facing locations; edits use byte spans. `repair(text)` applies edits in source order without reserialization and returns only the recovered value's span. Every source-changing scanner decision emits an edit. Test the whole returned text with `JSON.parse` and compare its value with recovery.

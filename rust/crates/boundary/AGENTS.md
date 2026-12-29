# Boundary crate (foreign and async calls)

**Foreign whole-input calls resume their original reader, never stream semantics or reparsing.** A lazy iterator stops after one result; native async calls project their terminal verb from that state. Cancellation closes that state and returns only owned recovery.
For host-driven pauses inside a root, keep the source and its borrowing operation inside one pinned owning future; do not detach or rebuild the accumulated tree at each checkpoint. Encode before releasing that owner, and bound pending delivery to one result.
Single-result verbs finish through `Reader::finish` (projection plus the later-value check); `parse_many` yields without inspecting later roots. Test foreign and async routes directly: core corpus replay alone does not exercise host ownership or cancellation.
Detach pending selected matches once when a foreign pull must own them; later pulls move that owned queue rather than copying its remaining values again.

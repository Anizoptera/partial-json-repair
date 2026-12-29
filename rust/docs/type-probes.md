# Type probes

A plan line that rests on a borrow, ownership or lifetime claim is proved by a compiled probe (`rust/AGENTS.md`, the plan rules); this file owns how to build that probe and read its result.

Rust's variance, borrow and lifetime rules decide feasibility, and they defeat reasoning: `&mut T` is invariant in `T`, so state typed `'static` cannot be lent where `&mut State<'a>` is expected, and a `&mut State<'s>` field makes its holder invariant in `'s`, so every caller that shrinks `'s` breaks even where the lend itself compiles: the probe must include the holder's real uses, not the borrow alone. **A failing probe rejects nothing until you read every error:** one that a local signature change removes (a helper typed `Reader<'a, 'a>` generalised to `'s: 'a`) is work, never a blocker; count only errors no local change removes. A zero-size marker (`PhantomData<fn(&'s ()) -> &'s ()>` on the state type) reproduces invariance in one line, so the probe costs one `cargo check`.

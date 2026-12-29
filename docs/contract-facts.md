# Contract facts

Stream-consumption recipes must handle failed outcomes and release owned scheduled work in
`finally`. Compiling an example proves its types, not that cancellation, source failure or a
throwing handler stops its background work.
Preview recipes render available failed recovery before notifying failure handlers; another
animation frame may never run. Keep that recovery separate from successful returned values.
Multiplexed stream recipes pass the source identifier with every outcome, including EOF recovery;
equal payloads cannot identify which call or block produced them.

Facts about the PROBLEM, not about the old code, so they survive the rewrite and bind the Rust port
too.

- **Each completed stream value is delivered exactly once, by the first iteration after it
  completes** — a delta, not a running total. Values a caller did not read from an earlier `feed()`
  arrive first in the next iteration and count toward `maxRetained`. The consumer accumulates.
- **Recovery strategies run in priority order; changing the order changes results.** The sequence is
  part of the spec — porting the set without it is a silent behaviour change.
- **A plausible malformed spelling is implementation work, not a product-policy question.** Add a
  named, switchable recovery kind and corpus case. Escalate only when HLD priorities cannot rank
  competing user outcomes.
- **The dangerous-key set is exactly**: `__proto__`, `constructor`, `__defineGetter__`,
  `__defineSetter__`, `__lookupGetter__`, `__lookupSetter__`. One definition, one insertion point.
- **`confidence` (0.0–1.0) decays multiplicatively**, `∏(1 - penalty)`, never additively. `1.0`
  clean, `< 0.7` consider retrying the model, `< 0.5` likely garbled. Formatting repairs (trailing
  commas, single quotes, comments) carry **zero** penalty — nothing was guessed, so nothing is less
  certain. After release, moving those thresholds breaks consumers even though no type
  mentions them.


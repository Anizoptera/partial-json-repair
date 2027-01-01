//! Every value of a document in one pass, with no recursion on the caller's side.

use alloc::vec::Vec;
use core::mem::MaybeUninit;

use crate::document::view::Place;
use crate::{AzaJson, AzaJsonDocument, AzaJsonNumber, AzaJsonText};

/// Every value of a document or of one value in it, in the order of the source: a list or an object comes
/// before what it holds.
///
/// For a caller who does something with each value: adds up numbers, collects texts, looks for a word.
///
/// ```
/// use partial_json_repair::{AzaJson, AzaJsonNumber};
/// let order = partial_json_repair::parse(r#"{"items":[{"price":7},{"price":2.5}],"shipping":4}"#)?.value;
/// let prices = order.walk().filter(|met| met.key.is_some_and(|key| key.as_str() == Some("price")));
/// let sum: f64 = prices.filter_map(|met| match met.value {
///     AzaJson::Number(AzaJsonNumber::Double(price)) => Some(price),
///     _ => None,
/// }).sum();
/// assert_eq!(sum, 9.5);
/// # Ok::<(), Box<partial_json_repair::AzaJsonFailed<'static, partial_json_repair::AzaJsonParseFailure<'static>>>>(())
/// ```
///
/// Values stand one behind the other in this order already, so a walk reads them from the first to the last.
/// A function that calls itself for each list and object has every value handed over in memory, matched
/// twice and paid for with a call, several times the cost, and input nested deep enough ends its stack.
#[derive(Clone)]
pub struct AzaJsonWalk<'v> {
    /// The document. Its own place says nothing here.
    within: Option<Place<'v>>,
    /// Where the next key or value stands.
    at: usize,
    /// The innermost open list or object.
    inside: Around,
    /// Those around it, outermost first.
    around: Vec<Around>,
    /// A value which stands in no document, until it was handed out.
    alone: Option<AzaJson<'v>>,
}

/// A value an [`AzaJsonWalk`] met.
#[derive(Clone, Copy, Debug)]
pub struct AzaJsonMet<'v> {
    /// Its name, where it is the member of an object.
    pub key: Option<AzaJsonText<'v>>,
    /// The value. What a list or an object holds is met next.
    pub value: AzaJson<'v>,
    /// How many lists and objects of the walk are around it.
    pub depth: usize,
}

impl<'v> AzaJsonMet<'v> {
    fn alone(value: AzaJson<'v>) -> Self {
        Self {
            key: None,
            value,
            depth: 0,
        }
    }
}

/// As the values it still meets.
impl core::fmt::Debug for AzaJsonWalk<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl AzaJsonDocument<'_> {
    /// Every value of the document, the root first: see [`AzaJsonWalk`].
    #[must_use]
    #[inline]
    pub fn walk(&self) -> AzaJsonWalk<'_> {
        self.root().walk()
    }
}

impl<'v> AzaJson<'v> {
    /// This value and every one inside it: see [`AzaJsonWalk`].
    #[must_use]
    #[inline]
    pub fn walk(&self) -> AzaJsonWalk<'v> {
        let within = self.container();
        let (at, end) = within.map_or((0, 0), |place| {
            let (doc, at, _) = place.open();
            (at, doc.next(at))
        });
        AzaJsonWalk {
            within,
            at,
            inside: Around { end, keyed: false },
            around: Vec::new(),
            alone: within.is_none().then_some(*self),
        }
    }
}

/// Puts a list or an object around the values that come next.
#[inline(always)]
fn enter(around: &mut Vec<Around>, outer: Around) {
    // Small values that nest deep are common, and growing step by step from four costs them more than all
    // the rest of the walk.
    if around.capacity() == 0 {
        around.reserve_exact(32);
    }
    around.push(outer);
}

/// What stands around the values that come next: where the innermost open list or object ends, and whether it
/// is an object, so that a key stands before each value.
#[derive(Clone, Copy)]
struct Around {
    end: usize,
    keyed: bool,
}

/// How many lists and objects around a value a fold keeps beside its loop. Few documents nest deeper, and a small
/// one then costs no memory from the heap, which took longer than its whole walk. The room is not cleared, so what
/// stays empty costs nothing.
const NEAR: usize = 32;

/// The lists and objects a fold has open around the innermost one.
struct Open {
    /// Those opened first in the fold.
    near: [MaybeUninit<Around>; NEAR],
    /// How many were opened in the fold. As many places of `near` are written, or all.
    count: usize,
    /// Those which were open before it, and above them the ones `near` has no room for.
    far: Vec<Around>,
}

#[expect(
    unsafe_code,
    reason = "clearing the places would cost a small document as much as its walk"
)]
impl Open {
    #[inline(always)]
    fn enter(&mut self, outer: Around) {
        match self.near.get_mut(self.count) {
            Some(place) => {
                place.write(outer);
            }
            None => enter(&mut self.far, outer),
        }
        self.count += 1;
    }

    #[inline(always)]
    fn leave(&mut self) -> Option<Around> {
        let Some(count) = self.count.checked_sub(1) else {
            return self.far.pop();
        };
        self.count = count;
        match self.near.get(count) {
            // SAFETY: each place below the count is written, when the count came by it.
            Some(place) => Some(unsafe { place.assume_init() }),
            None => self.far.pop(),
        }
    }
}

/// What is around the value at `at`, behind each list and object which ends there. `None`: nothing comes
/// behind them.
#[inline]
fn behind_ended(around: &mut Vec<Around>, at: usize) -> Option<Around> {
    loop {
        let outer = around.pop()?;
        if outer.end != at {
            return Some(outer);
        }
    }
}

impl<'v> Iterator for AzaJsonWalk<'v> {
    type Item = AzaJsonMet<'v>;

    // Inlined on purpose, and `around` is lent to no function where it stands: once the address of a part of
    // the walk is given away, all of it stays in memory, and each value waits for the place of the next one
    // to come back from there.
    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        if self.at == self.inside.end {
            let mut around = core::mem::take(&mut self.around);
            let outer = behind_ended(&mut around, self.at);
            self.around = around;
            let Some(outer) = outer else {
                return self.alone.take().map(AzaJsonMet::alone);
            };
            self.inside = outer;
        }
        let within = self.within?;
        let mut key = None;
        if self.inside.keyed {
            let name = within.moved(self.at);
            key = Some(name.string(name.val()));
            self.at += 1;
        }
        let depth = self.around.len();
        let (value, behind) = crate::document::view::yy_step(within.moved(self.at));
        self.at += 1;
        let keyed = matches!(value, AzaJson::Object(_));
        if keyed || matches!(value, AzaJson::Array(_)) {
            let mut around = core::mem::take(&mut self.around);
            enter(&mut around, self.inside);
            self.around = around;
            self.inside = Around { end: behind, keyed };
        }
        Some(AzaJsonMet { key, value, depth })
    }

    /// Hands every value left to `each`, as `for_each`, `sum`, `count` and others do.
    ///
    /// The loop is ours here, so `each` is called apart for each kind of value: what it asks of the kind is
    /// known where it is compiled, and no value is put together to be taken apart again.
    #[inline]
    fn fold<B, F: FnMut(B, Self::Item) -> B>(self, start: B, mut each: F) -> B {
        use crate::yy::Kind;
        let Self {
            within,
            mut at,
            mut inside,
            around,
            alone,
        } = self;
        let mut all = start;
        let Some(within) = within else {
            return match alone {
                Some(value) => each(all, AzaJsonMet::alone(value)),
                None => all,
            };
        };
        let doc = within.open().0;
        let mut depth = around.len();
        let mut open = Open {
            near: [MaybeUninit::uninit(); NEAR],
            count: 0,
            far: around,
        };
        loop {
            while at == inside.end {
                let Some(outer) = open.leave() else {
                    return all;
                };
                inside = outer;
                depth -= 1;
            }
            let mut key = None;
            if inside.keyed {
                let name = within.moved(at);
                key = Some(name.string(name.val()));
                at += 1;
            }
            let here = within.moved(at);
            let v = here.val();
            at += 1;
            let met = |value| AzaJsonMet { key, value, depth };
            all = match v.kind() {
                Kind::Str => each(all, met(AzaJson::String(here.string(v)))),
                Kind::Double => each(all, met(AzaJson::Number(AzaJsonNumber::Double(v.double())))),
                Kind::Array | Kind::Object => {
                    let keyed = v.kind() == Kind::Object;
                    open.enter(inside);
                    inside = Around {
                        end: doc.behind(v, at - 1),
                        keyed,
                    };
                    let met = met(crate::document::view::yy_step(here).0);
                    depth += 1;
                    each(all, met)
                }
                _ => each(all, met(crate::document::view::yy_step(here).0)),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use crate::{AzaJson, AzaJsonNumbers, AzaJsonParser, AzaJsonText, canonical_of};

    type Seen = Vec<(Option<String>, String, usize)>;

    /// The walk as a caller writes it who calls himself for each list and object.
    fn by_calls(key: Option<AzaJsonText<'_>>, value: AzaJson<'_>, depth: usize, seen: &mut Seen) {
        seen.push((
            key.map(|key| alloc::format!("{key:?}")),
            canonical_of(&value),
            depth,
        ));
        match value {
            AzaJson::Array(items) => {
                (items.iter()).for_each(|item| by_calls(None, item, depth + 1, seen));
            }
            AzaJson::Object(object) => {
                (object.members())
                    .for_each(|(key, item)| by_calls(Some(key), item, depth + 1, seen));
            }
            _ => {}
        }
    }

    fn agrees(value: AzaJson<'_>, text: &str) {
        let mut expected = Seen::new();
        by_calls(None, value, 0, &mut expected);
        let told = |met: super::AzaJsonMet<'_>| {
            let key = met.key.map(|key| alloc::format!("{key:?}"));
            (key, canonical_of(&met.value), met.depth)
        };
        assert_eq!(value.walk().map(told).collect::<Seen>(), expected, "{text}");
        // Its own loop, from the start and behind any number of single steps.
        for steps in 0..=expected.len() {
            let mut walk = value.walk();
            let mut seen: Seen = walk.by_ref().take(steps).map(told).collect();
            walk.for_each(|met| seen.push(told(met)));
            assert_eq!(seen, expected, "{text} behind {steps}");
        }
    }

    /// Small, since the proof run has it judged by an interpreter that sees reads of what nobody wrote.
    #[test]
    fn levels_around_the_last_place_beside_the_loop_are_left_as_entered() {
        for levels in [super::NEAR - 1, super::NEAR, super::NEAR + 2] {
            let text = "[".repeat(levels) + "{\"a\":1}" + &",2]".repeat(levels);
            let value = crate::parse(&*text).expect("clean").value;
            let mut depths = Vec::new();
            value.walk().for_each(|met| depths.push(met.depth));
            let expected: Vec<usize> = (0..=levels + 1).chain((1..=levels).rev()).collect();
            assert_eq!(depths, expected);
        }
    }

    #[test]
    fn a_walk_meets_what_calls_for_each_container_meet() {
        let deep = "[".repeat(40) + "1" + &"]".repeat(40);
        let texts = [
            "7",
            "\"a\"",
            "null",
            "[]",
            "{}",
            "[[],{},[[]],{\"a\":{}}]",
            r#"{"a":1,"b":[1.5,-0,1e400,12345678901234567890123,{"c":"\ud800","":true}],"a":"again"}"#,
            r#"[[1,2],[3,[4]],{"x":[5,{"y":6}],"z":7},8]"#,
            // Read by recovery, one of them cut.
            r#"{a:1,'b':[None,undefined,NaN,{c:2}]}"#,
            r#"{"a":[1,{"b":"unfinis"#,
            &deep,
        ];
        for text in texts {
            for numbers in [AzaJsonNumbers::WHEN_READ, AzaJsonNumbers::WHILE_PARSING] {
                for exact_numbers in [false, true] {
                    let parser = AzaJsonParser {
                        numbers,
                        exact_numbers,
                        ..AzaJsonParser::default()
                    };
                    let read = parser.parse(text).expect("a value").value;
                    agrees(read.root(), text);
                    // From a value inside, nothing behind it is met.
                    read.root().walk().for_each(|met| agrees(met.value, text));
                }
            }
        }
    }
}

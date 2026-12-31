//! What a live view gained, read against a schema: each change names the one node a screen has to
//! draw again, so nothing walks the rest of the partial.

use super::{AzaJsonChange, AzaJsonChangeKind, Changes, News, Place};
use crate::document::view;
use crate::outcome::AzaJsonCompletion;
use crate::schema::{AzaJsonPartialNode, AzaJsonSchemaReading, Cut, shown_cut};
use crate::stored::Reads;
use crate::yy::SharedDoc;
use crate::{AzaJsonDocument, AzaJsonPathStep, AzaJsonString};
use core::cell::OnceCell;

/// One change of a stream's live view read against a schema, from
/// `AzaJsonStreamParser::partial_changes`.
///
/// Drawing [`Self::node`] at [`Self::path`] for each of them in order gives what drawing the whole
/// partial (`AzaJsonParser::project_partial`) gives.
#[derive(Debug)]
pub struct AzaJsonPartialChange<'v> {
    /// What to draw there now, in place of what stood there: the value that changed, or the
    /// outermost one around it that this change can show, hide or read by another branch
    /// (`x-gate`, `x-atomic`, `anyOf`, `oneOf`).
    pub node: AzaJsonPartialNode<'v, 'v>,
    /// When `node` is a string that got longer: what came behind the text told before, without the
    /// parser's `cut_suffix`, for a screen that appends.
    pub added: Option<AzaJsonString<'v>>,
    place: Place<'v>,
    depth: usize,
}

impl<'v> AzaJsonPartialChange<'v> {
    /// Where `node` stands: the steps from the root. Empty for the root itself.
    pub fn path(&self) -> impl Iterator<Item = AzaJsonPathStep<'v>> + 'v {
        let place = self.place;
        (0..self.depth).map(move |at| place.step(at))
    }

    /// The last step of [`Self::path`]: the member's key or the item's index. `None` for the root.
    #[must_use]
    pub fn step(&self) -> Option<AzaJsonPathStep<'v>> {
        Some(self.place.step(self.depth.checked_sub(1)?))
    }

    /// How many steps [`Self::path`] has.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }
}

/// Which node a gain of the string the text stands in draws. While the text stays in it nothing around
/// it changes, so the way down through the schema is taken once for all its tokens.
pub(in crate::stream) struct Drawn {
    /// Kept, so that no other schema can come to stand at its address.
    schema: AzaJsonSchemaReading,
    depth: usize,
    node: usize,
}

/// The changes since the last look, each read against the schema.
pub(in crate::stream) struct PartialChanges<'v> {
    changes: Changes<'v>,
    schema: &'v AzaJsonSchemaReading,
    cut: Cut<'v>,
    from: ToldFrom<'v>,
}

/// Where the changes come from.
enum ToldFrom<'v> {
    /// The value was read anew, and is told once.
    Whole(Option<&'v AzaJsonDocument<'static>>),
    /// The value grew where it stands.
    Grown {
        doc: (&'v SharedDoc, Reads),
        /// The containers the text is still writing.
        open: &'v [usize],
        drawn: &'v OnceCell<Drawn>,
    },
}

impl<'v> PartialChanges<'v> {
    pub(in crate::stream) fn grown(
        doc: (&'v SharedDoc, Reads),
        news: News<'v>,
        schema: &'v AzaJsonSchemaReading,
        completion: &'v AzaJsonCompletion,
        drawn: &'v OnceCell<Drawn>,
    ) -> Self {
        let open = news.open;
        Self {
            changes: Changes::grown(doc.0, doc.1, news),
            schema,
            cut: shown_cut(completion.cut.as_deref()),
            from: ToldFrom::Grown { doc, open, drawn },
        }
    }

    /// The value stands for all told before; `None`: nothing changed.
    pub(in crate::stream) fn whole(
        value: Option<(&'v AzaJsonDocument<'static>, &'v AzaJsonCompletion)>,
        schema: &'v AzaJsonSchemaReading,
    ) -> Self {
        Self {
            changes: Changes::whole(None),
            schema,
            cut: value.and_then(|(_, completion)| shown_cut(completion.cut.as_deref())),
            from: ToldFrom::Whole(value.map(|(document, _)| document)),
        }
    }
}

impl<'v> Iterator for PartialChanges<'v> {
    type Item = AzaJsonPartialChange<'v>;

    fn next(&mut self) -> Option<Self::Item> {
        let schema = self.schema.schema();
        let ((doc, reads), containers, drawn) = match &mut self.from {
            &mut ToldFrom::Grown { doc, open, drawn } => (doc, open, drawn),
            ToldFrom::Whole(document) => {
                return Some(AzaJsonPartialChange {
                    node: AzaJsonPartialNode::of(schema, document.take()?, self.cut),
                    added: None,
                    place: Place::ROOT,
                    depth: 0,
                });
            }
        };
        let AzaJsonChange { kind, place } = self.changes.next()?;
        let (open, added) = match kind {
            AzaJsonChangeKind::Whole(_) => (self.cut.is_some(), None),
            AzaJsonChangeKind::Added { open, .. } => (open, None),
            AzaJsonChangeKind::Text { added, open, .. } => (open, Some(added)),
            AzaJsonChangeKind::Closed(_) => (false, None),
        };
        let steps = place.steps();
        // Where so many steps lead, and whether the text is still writing the value there.
        let value = |at: usize| match place.around.get(at) {
            Some(&(around, _)) => (
                view::Place::in_yy(doc, around, reads),
                containers.get(at) == Some(&around),
            ),
            None => (view::Place::in_yy(doc, place.value, reads), open),
        };
        let (depth, node) = match drawn.get().filter(|_| open && added.is_some()) {
            Some(drawn) if drawn.schema.is(self.schema) => {
                let (depth, node) = (drawn.depth, drawn.node);
                (
                    depth,
                    AzaJsonPartialNode::at(schema, node, value(depth), depth, self.cut),
                )
            }
            _ => {
                let (depth, node) = schema.drawn_for(self.cut, steps, value, |at| place.step(at));
                if open && added.is_some() {
                    // Another schema's node may be kept already; this one is then found each time.
                    let _ = drawn.set(Drawn {
                        schema: self.schema.clone(),
                        depth,
                        node: node.schema_node(),
                    });
                }
                (depth, node)
            }
        };
        Some(AzaJsonPartialChange {
            node,
            added: added.filter(|_| depth == steps),
            place,
            depth,
        })
    }
}

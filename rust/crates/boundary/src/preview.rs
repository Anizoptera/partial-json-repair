//! Read only undelivered preview state; completion alone does not establish delivery.

use alloc::vec::Vec;
use partial_json_repair::{AzaJsonSnapshot, AzaJsonViewFailure, AzaJsonViewSnapshot};

/// The root index a view reports, for both view shapes.
trait Indexed {
    fn value_index(&self) -> usize;
}

impl<T> Indexed for &AzaJsonSnapshot<T> {
    fn value_index(&self) -> usize {
        self.value_index
    }
}

impl Indexed for AzaJsonViewSnapshot<'_> {
    fn value_index(&self) -> usize {
        self.value_index
    }
}

fn undelivered<'a, S: Indexed>(
    view: Result<Option<S>, AzaJsonViewFailure<'a, S>>,
    next_value_index: usize,
) -> Result<Option<S>, AzaJsonViewFailure<'a, S>> {
    match view {
        Ok(value) => Ok(value.filter(|value| value.value_index() >= next_value_index)),
        Err(failed)
            if failed
                .recovered
                .as_ref()
                .is_some_and(|value| value.value_index() < next_value_index) =>
        {
            Ok(None)
        }
        Err(failed) => Err(failed),
    }
}

impl crate::ConfiguredStream {
    pub(super) fn preview(&mut self) -> Vec<u8> {
        // Selection can deliver several members before their root closes. Only recovery's root
        // cursor knows whether a completed snapshot still awaits source lookahead or delivery.
        macro_rules! encode {
            ($stream:expr, $encode:ident) => {{
                let next = $stream.boundary_next_value_index();
                crate::$encode(undelivered($stream.view(), next))
            }};
        }
        match self {
            Self::WholeView(stream) => encode!(stream, snapshot),
            Self::SelectedView(stream) => encode!(stream, selected_snapshot),
            Self::WholeSummaryView(stream) => encode!(stream, snapshot),
            Self::SelectedSummaryView(stream) => encode!(stream, selected_snapshot),
            Self::PullView(stream) => encode!(stream, snapshot),
            Self::PullSelectedView(stream) => encode!(stream, selected_snapshot),
            Self::PullSummaryView(stream) => encode!(stream, snapshot),
            Self::PullSelectedSummaryView(stream) => encode!(stream, selected_snapshot),
            _ => crate::invalid(7),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{ConfiguredParser, SNAPSHOT_NONE};
    use partial_json_repair::{AzaJsonParser, AzaJsonPathSegment};

    #[test]
    fn previews_follow_root_delivery_for_values_matches_summaries_and_pulls() {
        for selected in [false, true] {
            let parser = if selected {
                ConfiguredParser::Selected(
                    AzaJsonParser::default()
                        .select(alloc::vec![alloc::vec![AzaJsonPathSegment::Key(
                            "a".into()
                        )]])
                        .expect("selector"),
                )
            } else {
                ConfiguredParser::Whole(AzaJsonParser::default())
            };
            for flags in [4, 5, 20, 21] {
                let mut stream = parser.stream(flags).expect("view mode");
                assert_eq!(stream.read(3), alloc::vec![1, SNAPSHOT_NONE]);
                let _ = stream.feed(b"\x01\x01\x00{\"a\":\"par");
                if flags & 16 != 0 {
                    let _ = stream.read(2);
                }
                let current = stream.read(0);
                assert_eq!(
                    stream.read(3),
                    current,
                    "selected {selected}, flags {flags}"
                );
                assert_ne!(current, alloc::vec![1, SNAPSHOT_NONE]);
                let _ = stream.feed(b"\x01\x01\x00t\"} ");
                if flags & 16 != 0 {
                    // One selected match is not the end of its feed drain; settle the same
                    // delivery boundary that an eager feed reaches before reading its view.
                    loop {
                        let batch = stream.read(2);
                        assert_eq!(batch[1] & 0x7f, crate::MANY);
                        if batch.len() == 10 {
                            break;
                        }
                    }
                }
                assert_eq!(
                    stream.read(3),
                    alloc::vec![1, SNAPSHOT_NONE],
                    "never replay a delivered root"
                );
                assert_ne!(
                    stream.read(0),
                    alloc::vec![1, SNAPSHOT_NONE],
                    "ordinary views retain the finished result; selected {selected}, flags {flags}"
                );
            }
        }
    }

    #[test]
    fn a_completed_candidate_still_waiting_for_lookahead_remains_a_preview() {
        let parser = ConfiguredParser::Whole(AzaJsonParser::default());
        let mut stream = parser.stream(4).expect("view mode");
        // A root string whose closing quote ends the input stays undecided (prose may follow) on
        // every route; a closed container root is final at its closer and delivered at once.
        let _ = stream.feed(b"\x01\x01\x00\"x\"");
        assert_eq!(stream.read(3), stream.read(0));
        assert_ne!(stream.read(3), alloc::vec![1, SNAPSHOT_NONE]);
        let _ = stream.end();
        assert_eq!(stream.read(3), alloc::vec![1, SNAPSHOT_NONE]);
    }
}

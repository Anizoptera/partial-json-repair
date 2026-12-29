//! Encode one non-EOF stop from the stream that owns the received input.

use super::{ConfiguredStream, VERSION, aborted};
use alloc::vec::Vec;
use partial_json_repair::boundary::Stopped;

impl ConfiguredStream {
    fn closed(&self) -> bool {
        match self {
            Self::Cooperative(stream) => stream.is_closed(),
            Self::PullMany(stream) => stream.is_closed(),
            Self::Pull(stream) => stream.is_closed(),
            Self::PullView(stream) => stream.is_closed(),
            Self::PullSelected(stream) => stream.is_closed(),
            Self::PullSelectedView(stream) => stream.is_closed(),
            Self::PullFragments(stream) => stream.is_closed(),
            Self::PullSourceFragments(stream) => stream.is_closed(),
            Self::PullSummary(stream) => stream.is_closed(),
            Self::PullSummaryView(stream) => stream.is_closed(),
            Self::PullSelectedSummary(stream) => stream.is_closed(),
            Self::PullSelectedSummaryView(stream) => stream.is_closed(),
            Self::PullFragmentSummary(stream) => stream.is_closed(),
            Self::PullSourceFragmentSummary(stream) => stream.is_closed(),
            Self::Whole(stream) => stream.boundary_closed(),
            Self::Selected(stream) => stream.boundary_closed(),
            Self::WholeSummary(stream) => stream.boundary_closed(),
            Self::SelectedSummary(stream) => stream.boundary_closed(),
            Self::Fragments(stream) => stream.boundary_closed(),
            Self::FragmentSummary(stream) => stream.boundary_closed(),
            Self::SourceFragments(stream) => stream.boundary_closed(),
            Self::SourceFragmentSummary(stream) => stream.boundary_closed(),
            Self::WholeView(stream) => stream.boundary_closed(),
            Self::SelectedView(stream) => stream.boundary_closed(),
            Self::WholeSummaryView(stream) => stream.boundary_closed(),
            Self::SelectedSummaryView(stream) => stream.boundary_closed(),
        }
    }

    pub(super) fn mark_finished(&self, output: &mut [u8]) {
        // Error-budget stops keep their refusal tag. Put terminal state in the existing batch
        // tag so hosts neither guess from that tag nor pull another source chunk to find out.
        if self.closed() && output.get(1) == Some(&super::MANY) {
            output[1] |= 0x80;
        }
    }

    /// Reads a view (0), stops (1), pulls (2), reads a preview (3), or advances whole-input work (4).
    #[must_use]
    pub fn read(&mut self, mode: u8) -> Vec<u8> {
        match mode {
            0 => self.snapshot(),
            1 => self.stop(),
            3 => self.preview(),
            4 => match self {
                Self::Cooperative(stream) => stream.advance(),
                _ => super::invalid(3),
            },
            2 => {
                let mut output = match self {
                    Self::PullMany(stream) => stream
                        .pull(super::encode_initial)
                        .unwrap_or_else(|| super::many(core::iter::empty())),
                    Self::Pull(stream) => super::many(stream.next().into_iter()),
                    Self::PullView(stream) => super::many(stream.next().into_iter()),
                    Self::PullSelected(stream) => super::selected_many(stream.next().into_iter()),
                    Self::PullSelectedView(stream) => {
                        super::selected_many(stream.next().into_iter())
                    }
                    Self::PullFragments(stream) => super::fragment_many(stream.next().into_iter()),
                    Self::PullSourceFragments(stream) => {
                        super::response::source_fragment::many(stream.next().into_iter())
                    }
                    Self::PullSummary(stream) => super::many_events(stream.next().into_iter()),
                    Self::PullSummaryView(stream) => super::many_events(stream.next().into_iter()),
                    Self::PullSelectedSummary(stream) => {
                        super::selected_events(stream.next().into_iter())
                    }
                    Self::PullSelectedSummaryView(stream) => {
                        super::selected_events(stream.next().into_iter())
                    }
                    Self::PullFragmentSummary(stream) => {
                        super::fragment_events(stream.next().into_iter())
                    }
                    Self::PullSourceFragmentSummary(stream) => {
                        super::response::source_fragment::events(stream.next().into_iter())
                    }
                    _ => return super::invalid(3),
                };
                self.mark_finished(&mut output);
                output
            }
            _ => super::invalid(3),
        }
    }

    /// Stops without finalizing pending syntax or repeating values already delivered.
    #[must_use]
    pub fn stop(&mut self) -> Vec<u8> {
        let stopped = match self {
            Self::Cooperative(stream) => return stream.stop(),
            Self::PullMany(stream) => {
                return stream.stop(|stopped| {
                    let stopped = Stopped {
                        recovered: stopped.recovered,
                        completion: stopped.completion,
                        matches: stopped.matches,
                        diagnostics: stopped.diagnostics,
                    };
                    let mut out = alloc::vec![VERSION];
                    aborted(&stopped, &mut out);
                    out
                });
            }
            Self::Pull(stream) => stream.stop(),
            Self::PullView(stream) => stream.stop(),
            Self::PullSelected(stream) => stream.stop(),
            Self::PullSelectedView(stream) => stream.stop(),
            Self::PullFragments(stream) => stream.stop(),
            Self::PullSourceFragments(stream) => stream.stop(),
            Self::PullSummary(stream) => stream.stop(),
            Self::PullSummaryView(stream) => stream.stop(),
            Self::PullSelectedSummary(stream) => stream.stop(),
            Self::PullSelectedSummaryView(stream) => stream.stop(),
            Self::PullFragmentSummary(stream) => stream.stop(),
            Self::PullSourceFragmentSummary(stream) => stream.stop(),
            Self::Whole(stream) => stream.boundary_stop(),
            Self::Selected(stream) => stream.boundary_stop(),
            Self::WholeSummary(stream) => stream.boundary_stop(),
            Self::SelectedSummary(stream) => stream.boundary_stop(),
            Self::Fragments(stream) => stream.boundary_stop(),
            Self::FragmentSummary(stream) => stream.boundary_stop(),
            Self::SourceFragments(stream) => stream.boundary_stop(),
            Self::SourceFragmentSummary(stream) => stream.boundary_stop(),
            Self::WholeView(stream) => stream.boundary_stop(),
            Self::SelectedView(stream) => stream.boundary_stop(),
            Self::WholeSummaryView(stream) => stream.boundary_stop(),
            Self::SelectedSummaryView(stream) => stream.boundary_stop(),
        };
        let stopped = Stopped {
            recovered: stopped.recovered,
            completion: stopped.completion,
            matches: stopped.matches,
            diagnostics: stopped.diagnostics,
        };
        let mut out = alloc::vec![VERSION];
        aborted(&stopped, &mut out);
        out
    }
}

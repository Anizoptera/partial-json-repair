//! Buffer accounting is enabled explicitly and follows the existing stream input owner.

use super::sealed::Measured;
use super::{
    AzaJsonStreamMode, AzaJsonStreamParser, FragmentStream, SelectedStream, ValueStream, sealed,
};

impl<M: AzaJsonStreamMode> AzaJsonStreamParser<M>
where
    M::State: sealed::Measured,
{
    /// Starts collecting retained-input statistics; enabling again preserves the interval.
    #[must_use]
    pub fn with_buffer_metrics(mut self) -> Self {
        self.0.enable_metrics();
        self
    }

    /// Requested carry-storage statistics, retained after close; absent until enabled.
    #[must_use]
    pub fn buffer_metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        self.0.metrics()
    }
}

impl sealed::Measured for ValueStream {
    fn enable_metrics(&mut self) {
        match &mut self.held {
            Some(held) => held.buffer_mut().enable_metrics(),
            None => {
                self.metrics.get_or_insert_default();
            }
        }
    }
    fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        match &self.held {
            Some(held) => held.buffer().metrics(),
            None => self.metrics.as_deref(),
        }
    }
}

macro_rules! delegate {
    ($($state:ty),*) => {$(
        impl sealed::Measured for $state {
            fn enable_metrics(&mut self) { self.stream.enable_metrics(); }
            fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> { self.stream.metrics() }
        }
    )*};
}
delegate!(FragmentStream);

impl sealed::Measured for SelectedStream {
    fn enable_metrics(&mut self) {
        self.stream.enable_metrics();
    }
    fn metrics(&self) -> Option<&crate::AzaJsonBufferMetrics> {
        self.stream.metrics()
    }
}

#[cfg(test)]
mod tests {
    use crate::{AzaJsonBufferMetrics, AzaJsonStreamParser};

    #[test]
    fn retained_tail_is_counted_once_and_terminal_cleanup_preserves_totals() {
        let mut stream = AzaJsonStreamParser::default().with_buffer_metrics();
        assert_eq!(stream.feed("123").count(), 0);
        assert_eq!(stream.feed("45").count(), 0);
        assert_eq!(
            stream.buffer_metrics(),
            Some(&AzaJsonBufferMetrics {
                retained_bytes: 5,
                peak_retained_bytes: 5,
                compactions: 0,
            })
        );
        assert_eq!(
            stream.end().next().expect("root").expect("value").value,
            crate::AzaJson::Number(crate::AzaJsonNumber::Double(12345.0))
        );
        assert_eq!(
            stream.buffer_metrics(),
            Some(&AzaJsonBufferMetrics {
                retained_bytes: 0,
                peak_retained_bytes: 5,
                compactions: 1,
            })
        );
        stream.close();
        assert_eq!(stream.buffer_metrics().expect("enabled").compactions, 1);
    }

    #[test]
    fn abandonment_releases_carry_and_metrics_count_the_drained_chunk() {
        let mut ordinary = AzaJsonStreamParser::default();
        assert_eq!(ordinary.feed("123").count(), 0);
        assert!(ordinary.buffer_metrics().is_none());
        let mut stream = AzaJsonStreamParser::default().with_buffer_metrics();
        assert_eq!(stream.feed("{\"n\":0}\n").count(), 1);
        // The drained chunk is copied into the stream buffer and counts until a batched release
        // (`RELEASE_FEEDS`/`RELEASE_UNITS` in `values.rs`) drops it.
        assert_eq!(
            stream.buffer_metrics(),
            Some(&AzaJsonBufferMetrics {
                retained_bytes: 8,
                peak_retained_bytes: 8,
                compactions: 0,
            })
        );
        assert_eq!(stream.feed("456").count(), 0);
        drop(stream.feed("7"));
        assert_eq!(
            stream.buffer_metrics(),
            Some(&AzaJsonBufferMetrics {
                retained_bytes: 0,
                peak_retained_bytes: 12,
                compactions: 1,
            })
        );
    }

    #[test]
    fn selection_fragments_and_views_keep_the_same_buffer_accounting() {
        macro_rules! check {
            ($stream:expr) => {{
                let mut stream = $stream.with_buffer_metrics();
                assert_eq!(stream.feed("123").count(), 0);
                assert_eq!(stream.buffer_metrics().expect("enabled").retained_bytes, 3);
                stream.end().for_each(drop);
                assert_eq!(
                    stream.buffer_metrics(),
                    Some(&AzaJsonBufferMetrics {
                        retained_bytes: 0,
                        peak_retained_bytes: 3,
                        compactions: 1,
                    })
                );
            }};
        }
        check!(AzaJsonStreamParser::default().viewed());
        #[cfg(feature = "select")]
        {
            let selected = crate::AzaJsonParser::default()
                .select(alloc::vec![alloc::vec![]])
                .expect("root selector");
            check!(selected.stream_parser());
            check!(selected.stream_parser().viewed());
            check!(
                selected
                    .clone()
                    .fragments()
                    .expect("fragments")
                    .stream_parser()
            );
            check!(
                selected
                    .source_fragments()
                    .expect("source fragments")
                    .stream_parser()
            );
        }
    }

    #[test]
    fn a_limit_failure_releases_retained_input_without_erasing_the_peak() {
        let mut stream = AzaJsonStreamParser::new(crate::AzaJsonParser {
            max_scalar: core::num::NonZeroUsize::new(3).expect("bound"),
            fail_fast: true,
            ..Default::default()
        })
        .with_buffer_metrics();
        assert_eq!(stream.feed("123").count(), 0);
        let failed = stream
            .feed("4")
            .next()
            .expect("terminal outcome")
            .expect_err("scalar limit");
        assert!(matches!(
            failed.failure,
            crate::AzaJsonParseFailure::LimitReached {
                resource: crate::AzaJsonResource::Scalar,
                ..
            }
        ));
        assert_eq!(
            stream.buffer_metrics(),
            Some(&AzaJsonBufferMetrics {
                retained_bytes: 0,
                peak_retained_bytes: 4,
                compactions: 1,
            })
        );
    }
}

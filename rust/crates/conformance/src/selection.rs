//! Apply one recorded selection policy to whole-input and streaming consumers.

use partial_json_repair::{AzaJsonParser, AzaJsonSelectedParser, AzaJsonSelectorPath};

pub(super) fn configured(
    options: &AzaJsonParser,
    paths: Vec<AzaJsonSelectorPath<'static>>,
    occurrences: bool,
) -> AzaJsonSelectedParser {
    let selected = options
        .clone()
        .select(paths)
        .expect("profile was validated");
    if occurrences {
        selected.occurrences()
    } else {
        selected
    }
}

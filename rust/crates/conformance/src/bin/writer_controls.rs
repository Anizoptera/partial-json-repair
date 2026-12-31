//! Exercise native settings the binding fixes before replay. A JSON object
//! passed through a host map would already have lost repeated members.

use partial_json_repair::{
    AzaJsonDuplicateKeys, AzaJsonInput, AzaJsonNumbers, AzaJsonParser, canonical_of, stringify,
};
use std::io::{self, BufRead};

fn main() -> Result<(), Box<dyn core::error::Error>> {
    let text = std::env::args().nth(1).ok_or("missing source")?;
    for duplicate_keys in [AzaJsonDuplicateKeys::Keep, AzaJsonDuplicateKeys::Resolve] {
        for (hint, for_writing, numbers) in [
            ("none", false, AzaJsonNumbers::WHEN_READ),
            ("for_writing", true, AzaJsonNumbers::WHEN_READ),
            ("numbers", false, AzaJsonNumbers::WHILE_PARSING),
        ] {
            let parser = AzaJsonParser {
                duplicate_keys,
                for_writing,
                numbers,
                ..AzaJsonParser::default()
            };
            for (form, input) in [
                ("text", AzaJsonInput::from(text.as_str())),
                ("bytes", AzaJsonInput::from(text.as_bytes())),
            ] {
                let parsed = parser.parse(input).map_err(|error| format!("{error:?}"))?;
                let output =
                    stringify(parsed.value.root()).map_err(|error| format!("{error:?}"))?;
                println!("{form} {duplicate_keys:?} {hint} {}", output.text);
            }
        }
    }
    // A refusal produces no writer input. Check that value separately,
    // exposing the constructed value so any change in transit is visible.
    let parser = AzaJsonParser::default();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let parsed = parser
            .parse(line.as_str())
            .map_err(|error| format!("{error:?}"))?;
        let root = parsed.value.root();
        let input = canonical_of(&root);
        let output = stringify(root).map_err(|error| format!("{error:?}"))?;
        println!("{input}\t{}", output.text);
    }
    Ok(())
}

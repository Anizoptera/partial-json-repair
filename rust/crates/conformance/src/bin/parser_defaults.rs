//! Replay profiles set options explicitly, so they cannot reveal what an
//! unconfigured caller gets. Compare the host wire with the native constructor.
use partial_json_repair::{AzaJsonParser, AzaJsonSwitchableRepair};
use std::io::{self, Read};

fn main() -> io::Result<()> {
    let mut input = io::stdin().lock();
    for preset in std::env::args().skip(1) {
        let native = match preset.as_str() {
            "Default" | "LLM_BALANCED" => AzaJsonParser::default(),
            "STRICT" => AzaJsonParser::strict(),
            "COMPAT" => AzaJsonParser::compat(),
            "LLM_FULL" => AzaJsonParser::llm_full(),
            _ => return Err(io::Error::other(format!("Unknown preset {preset}"))),
        };
        let mut length = [0; 2];
        input.read_exact(&mut length)?;
        let mut wire = vec![0; usize::from(u16::from_le_bytes(length))];
        input.read_exact(&mut wire)?;
        println!("[{preset}]");
        compare(&wire, &native)?;
    }
    Ok(())
}

fn compare(wire: &[u8], native: &AzaJsonParser) -> io::Result<()> {
    let (binding, _, _) = partial_json_repair_boundary::decode_configuration(wire)
        .map_err(|_| io::Error::other("Default host configuration refused by Rust"))?;
    // Exhaustive patterns force new settings into the comparison. The
    // compiled schema cache is private state, never a default.
    macro_rules! fields {
        ($($field:ident),+) => {
            let AzaJsonParser { $($field: _,)+ recover: _, schemas: _ } = native;
            $(println!("{}\t{:?}\t{:?}", stringify!($field), binding.$field, native.$field);)+
        };
    }
    fields!(
        diagnostics,
        locations,
        max_depth,
        fail_fast,
        on_dangerous_key,
        duplicate_keys,
        null_prototype,
        custom_dangerous_keys,
        max_errors,
        max_diagnostics,
        max_buffer,
        max_scalar,
        max_retained,
        exact_numbers,
        numbers,
        keep_script_escapes,
        safe_text,
        for_writing,
        object_only,
        required_keys,
        skip,
        repair_broken,
        cut_suffix
    );
    for kind in AzaJsonSwitchableRepair::ALL {
        println!(
            "recover.{}\t{}\t{}",
            kind.as_str(),
            binding.recover.allows(kind),
            native.recover.allows(kind)
        );
    }
    Ok(())
}

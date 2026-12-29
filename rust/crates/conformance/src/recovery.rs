//! Rebuild the caller's switch set without relying on the binding's bit layout.
//! Other settings still come from the binding so a difference isolates recovery.

use super::{field, flag_of, text_of};
use partial_json_repair::{
    AzaJson, AzaJsonParser, AzaJsonRecoverSwitches, AzaJsonSwitchableRepair,
};

pub(super) fn apply(
    row: &AzaJson<'_>,
    flags: &AzaJson<'_>,
    parser: &mut AzaJsonParser,
) -> Result<(), String> {
    let request = field(row, "requested").ok_or("missing original recovery request")?;
    let overrides = field(&request, "recover");
    let mut native = AzaJsonRecoverSwitches::DEFAULT;
    for kind in AzaJsonSwitchableRepair::ALL {
        let name = kind.as_str();
        let group =
            field(flags, name).ok_or_else(|| format!("missing group declaration for {name}"))?;
        // A per-kind decision wins even when its group is disabled.
        let setting = overrides
            .as_ref()
            .and_then(|map| field(map, name))
            .or_else(|| field(&request, text_of(group)?));
        if let Some(setting) = setting {
            native = if flag_of(setting).ok_or_else(|| format!("expected a boolean for {name}"))? {
                native.with(kind)
            } else {
                native.without(kind)
            };
        }
        // Compare named choices only. Unassigned bits differ between ALL and
        // a wire mask carrying only the known vocabulary.
        if native.allows(kind) != parser.recover.allows(kind) {
            return Err(format!(
                "native {name} disagrees with the binding. Check group precedence and wire mapping"
            ));
        }
    }
    parser.recover = native;
    Ok(())
}

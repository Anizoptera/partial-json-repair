//! Declares `pjr_unverified_tiers` to the `unexpected_cfgs` lint. A member that sets
//! `[lints] workspace = true` cannot add its own lint table, so the declaration lives here.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(pjr_unverified_tiers)");
}

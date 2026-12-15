//! docs/TOOLS.md must match the registry. Regenerate with
//! `MESHFORGE_BLESS=1 cargo test -p mf-tools --test tools_doc` (or `meshforge tools --markdown`).

#[test]
fn tools_md_is_up_to_date() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/TOOLS.md");
    let fresh = mf_tools::docs::tools_markdown(&mf_tools::registry());
    if std::env::var_os("MESHFORGE_BLESS").is_some() {
        std::fs::write(&path, &fresh).unwrap();
        return;
    }
    let current = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        current == fresh,
        "docs/TOOLS.md is stale: run MESHFORGE_BLESS=1 cargo test -p mf-tools --test tools_doc"
    );
}

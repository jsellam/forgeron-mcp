//! docs/TOOLS.md must match the registry. Regenerate with
//! `FORGERON_MCP_BLESS=1 cargo test -p fm-tools --test tools_doc` (or `forgeron-mcp tools --markdown`).

#[test]
fn tools_md_is_up_to_date() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/TOOLS.md");
    let fresh = fm_tools::docs::tools_markdown(&fm_tools::registry());
    if std::env::var_os("FORGERON_MCP_BLESS").is_some() {
        std::fs::write(&path, &fresh).unwrap();
        return;
    }
    let current = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        current == fresh,
        "docs/TOOLS.md is stale: run FORGERON_MCP_BLESS=1 cargo test -p fm-tools --test tools_doc"
    );
}

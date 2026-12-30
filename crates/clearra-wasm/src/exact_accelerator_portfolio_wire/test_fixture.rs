use super::capture;

const FIXTURE_LEAF: &str = "v081-product-page-smoke";
const FIXTURE_FILE: &str = "portfolio-wire-smoke.json";

pub(super) fn write_portfolio_wire() {
    let configured = std::path::PathBuf::from(
        std::env::var_os("CLEARRA_REAL_PORTFOLIO_SMOKE_DIR").expect("explicit managed smoke root"),
    );
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .canonicalize()
        .unwrap();
    let root = configured.canonicalize().unwrap();
    assert_eq!(
        root,
        workspace
            .join("_local")
            .join("artifacts")
            .join(FIXTURE_LEAF)
    );
    let fixture = capture();
    // Identity is emitted by the compiled product, never supplied by this
    // writer. A local unverified binary cannot produce an exact-source fixture.
    let identity = &fixture["runtime_identity"];
    let source = identity["source_commit"].as_str().unwrap();
    assert_eq!(source.len(), 40);
    assert!(source
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    assert_eq!(identity["engine_build_id"], source);
    std::fs::write(
        root.join(FIXTURE_FILE),
        serde_json::to_vec_pretty(&fixture).unwrap(),
    )
    .unwrap();
}

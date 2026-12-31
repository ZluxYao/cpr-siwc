use gateway_plugin_sdk::{Capability, Manifest, PROTOCOL_VERSION, Stage};
use semver::Version;

#[test]
fn host_manifest_requires_cpr_370_rpc_v9_and_upstream_adapter_v5() {
    let manifest = Manifest::from_author_slice(include_bytes!("../../plugin.json")).unwrap();
    assert_eq!(PROTOCOL_VERSION, 9);
    assert_eq!(manifest.manifest_version, 2);
    let adapter = &manifest.contributes[&Capability::UpstreamAdapter];
    assert_eq!(adapter.version, 5);
    assert_eq!(adapter.stages, [Stage::Upstream]);
    assert_eq!(adapter.input_formats, ["openai"]);
    assert_eq!(adapter.output_formats, ["openai"]);
    assert!(manifest.contributes.contains_key(&Capability::Management));
    assert!(manifest.contributes.contains_key(&Capability::Maintenance));
    assert!(manifest.secret_fields.contains("encryptionKey"));
    let requirement = manifest.engines.codex_proxy_rs;
    assert!(!requirement.comparators.is_empty());
    for supported in [
        "3.70.0-rc.4",
        "3.70.0+build.1",
        "3.70.0",
        "3.70.1",
        "3.71.0",
        "3.99.0",
        "4.0.0",
    ] {
        assert!(
            requirement.matches(&Version::parse(supported).unwrap()),
            "{supported}"
        );
    }
    for unsupported in ["3.69.0", "3.70.0-rc.3"] {
        assert!(
            !requirement.matches(&Version::parse(unsupported).unwrap()),
            "{unsupported}"
        );
    }
}

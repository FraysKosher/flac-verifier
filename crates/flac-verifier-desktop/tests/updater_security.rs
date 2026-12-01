// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 FLAC VERIFIER Contributors
//! Security regression tests for the GitHub Releases auto-updater:
//! URL allowlist hardening (SSRF, HTTP downgrade, port/userinfo/traversal),
//! SemVer 2.0.0 comparison, offline mode isolation, and mandatory SHA-256 checks.

#[path = "../../flac-verifier-core/tests/common/mod.rs"]
mod common;

use flac_verifier_desktop::updater::{
    check_for_update, compute_file_sha256, is_newer_version, launch_installer, parse_semver,
    validate_release_page_url, validate_release_url, validate_sha256_hex, GITHUB_API_LATEST_URL,
    LATEST_JSON_URL, RELEASES_BASE_URL,
};

use common::TempTestDir;

#[test]
fn url_allowlist_blocks_ssrf_http_ports_userinfo_traversal_and_foreign_repos() {
    // Valid official URLs
    assert!(validate_release_url(LATEST_JSON_URL).is_ok());
    assert!(validate_release_url(GITHUB_API_LATEST_URL).is_ok());
    assert!(validate_release_url(
        "https://objects.githubusercontent.com/github-production-release-asset/12345/setup.exe"
    )
    .is_ok());
    assert!(validate_release_url(
        "https://release-assets.githubusercontent.com/assets/FLAC_Verifier_Setup.exe"
    )
    .is_ok());
    assert!(validate_release_page_url(RELEASES_BASE_URL).is_ok());
    assert!(validate_release_page_url(
        "https://github.com/FraysKosher/flac-verifier/releases/tag/v4.0.1"
    )
    .is_ok());

    // Hostile URLs that MUST be rejected
    let hostile_urls = [
        // HTTP plaintext downgrade
        "http://github.com/FraysKosher/flac-verifier/releases/latest/download/latest.json",
        // Non-HTTPS schemes
        "file:///C:/Windows/System32/calc.exe",
        "javascript:alert(1)",
        // Untrusted / attacker domains & suffix spoofing
        "https://evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://github.com.evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://127.0.0.1/FraysKosher/flac-verifier/releases/latest.json",
        "https://169.254.169.254/latest/meta-data/",
        // Embedded credentials / userinfo `@` host confusion
        "https://github.com@evil.example/FraysKosher/flac-verifier/releases/latest.json",
        "https://user:pass@github.com/FraysKosher/flac-verifier/releases/latest.json",
        // Non-443 ports
        "https://github.com:8443/FraysKosher/flac-verifier/releases/latest.json",
        "https://github.com:80/FraysKosher/flac-verifier/releases/latest.json",
        // Path traversal (literal & percent-encoded)
        "https://github.com/FraysKosher/flac-verifier/../../attacker/repo/releases/latest.json",
        "https://github.com/FraysKosher/flac-verifier/%2e%2e/attacker/repo/setup.exe",
        "https://github.com/FraysKosher/flac-verifier/%2f..%5cevil",
        // Different GitHub repo / arbitrary API endpoint
        "https://github.com/attacker/flac-verifier/releases/latest/download/latest.json",
        "https://api.github.com/repos/attacker/flac-verifier/releases/latest",
        // Control chars / fragments / backslashes
        "https://github.com/FraysKosher/flac-verifier/releases/latest\r\nHost: evil",
        "https://github.com/FraysKosher/flac-verifier/releases#frag",
        r"https://github.com\FraysKosher\flac-verifier",
    ];

    for url in hostile_urls {
        assert!(
            validate_release_url(url).is_err(),
            "validate_release_url MUST reject hostile URL: {url}"
        );
    }

    // `validate_release_page_url` must reject even valid CDN download hosts and API endpoints
    for non_page in [
        GITHUB_API_LATEST_URL,
        "https://objects.githubusercontent.com/asset/setup.exe",
        "https://github.com/FraysKosher/flac-verifier/issues",
        "https://github.com/FraysKosher/flac-verifier/blob/main/README.md",
    ] {
        assert!(
            validate_release_page_url(non_page).is_err(),
            "validate_release_page_url MUST reject non-releases URL: {non_page}"
        );
    }
}

#[test]
fn semver_ordering_build_metadata_and_prereleases() {
    assert!(parse_semver("4.0.0").is_ok());
    assert!(parse_semver("v4.0.1-rc.1+build42").is_ok());
    assert!(parse_semver("not-a-version").is_err());
    assert!(parse_semver("4.0.0.1").is_err());

    assert!(is_newer_version("4.0.0", "3.0.2"));
    assert!(is_newer_version("4.0.0", "3.0.2+rust"));
    assert!(is_newer_version("4.0.1", "4.0.0"));
    assert!(is_newer_version("4.0.0", "4.0.0-rc.1"));
    assert!(!is_newer_version("4.0.0-rc.1", "4.0.0"));
    assert!(!is_newer_version("4.0.0+build99", "4.0.0"));
    assert!(!is_newer_version("3.0.2", "4.0.0"));
}

#[test]
fn offline_mode_skips_network_completely() {
    let res = check_for_update("4.0.0", true, Some(false));
    assert_eq!(res["ok"], true);
    assert_eq!(res["available"], false);
    assert_eq!(res["reason"], "offline_mode");
}

#[test]
fn launch_installer_enforces_mandatory_valid_and_matching_sha256() {
    let dir = TempTestDir::new("upd_sha");
    let fake_exe = dir.write_file("FLAC_Verifier_Setup.exe", b"MZ-not-a-real-installer");
    let actual_sha = compute_file_sha256(&fake_exe).expect("compute sha256");
    assert_eq!(actual_sha.len(), 64);

    // Invalid / empty SHA-256 digests are rejected before touching the file
    assert!(validate_sha256_hex("").is_err());
    assert!(validate_sha256_hex("zzzz").is_err());
    assert!(validate_sha256_hex(&actual_sha).is_ok());

    let r_empty = launch_installer(&fake_exe.to_string_lossy(), "", None);
    assert_eq!(r_empty["ok"], false);

    let r_bad_hex = launch_installer(&fake_exe.to_string_lossy(), "not-a-sha256", None);
    assert_eq!(r_bad_hex["ok"], false);

    // Valid 64-hex SHA-256 that does NOT match file contents must fail
    let wrong_sha = "0".repeat(64);
    assert_ne!(wrong_sha, actual_sha);
    let r_mismatch = launch_installer(&fake_exe.to_string_lossy(), &wrong_sha, None);
    assert_eq!(
        r_mismatch["ok"], false,
        "mismatched SHA-256 must refuse to launch installer: {r_mismatch}"
    );

    // Nonexistent installer path must fail cleanly even with a valid SHA-256
    let missing = dir.path().join("missing_setup.exe");
    let r_missing = launch_installer(&missing.to_string_lossy(), &actual_sha, None);
    assert_eq!(r_missing["ok"], false);
}

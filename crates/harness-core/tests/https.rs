use harness_core::http_client::get_json;
use harness_core::installer::download_resumable;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use ureq::rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};

// Child processes isolate certificate environment variables from other tests.
#[test]
fn private_ca() {
    if let Ok(url) = std::env::var("HARNESS_FIXTURE_TLS_URL") {
        let destination = tempfile::tempdir().unwrap();
        let file = destination.path().join("download");
        let api = get_json(&url, None, 4);
        let download = download_resumable(&url, &file, None);
        if std::env::var("HARNESS_FIXTURE_TLS_TRUST").unwrap() == "yes" {
            assert_eq!(api.unwrap()["ok"], true);
            download.unwrap();
            assert_eq!(std::fs::read(file).unwrap(), br#"{"ok":true}"#);
        } else {
            assert!(api.is_err() && download.is_err() && !file.exists());
        }
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(signing_key.serialize_der());
    #[allow(deprecated)] // Match the provider selected by ureq 2.
    let tls = Arc::new(
        ServerConfig::builder_with_provider(ureq::rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key.into())
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let mut conn = StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), socket);
            if let Ok(1..) = conn.read(&mut [0; 4096]) {
                let _ = conn.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                );
                let _ = conn.flush();
            }
        }
    });
    let bundle = config.join("ca-bundle.pem");
    let wrong = config.join("wrong.pem");
    std::fs::write(
        &wrong,
        generate_simple_self_signed(vec!["127.0.0.1".into()])
            .unwrap()
            .cert
            .pem(),
    )
    .unwrap();
    let run = |trusted: bool, override_file: Option<&std::path::Path>| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "private_ca"])
            .env("LLM_HARNESS_HOME", tmp.path())
            .env("HARNESS_FIXTURE_TLS_URL", &url)
            .env(
                "HARNESS_FIXTURE_TLS_TRUST",
                if trusted { "yes" } else { "no" },
            );
        for key in ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE", "NODE_EXTRA_CA_CERTS"] {
            cmd.env_remove(key);
        }
        if let Some(file) = override_file {
            cmd.env("SSL_CERT_FILE", file);
        }
        let output = cmd.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    };
    run(false, None);
    std::fs::write(&bundle, cert.pem()).unwrap();
    run(true, None);
    run(false, Some(&wrong));
    std::fs::write(&wrong, "not a certificate").unwrap();
    run(false, Some(&wrong));
}

#[test]
#[ignore = "opt-in public HTTPS smoke test"]
fn public_roots() {
    let destination = tempfile::tempdir().unwrap();
    let file = destination.path().join("npm.json");
    let url = "https://registry.npmjs.org/npm/latest";
    assert_eq!(get_json(url, None, 15).unwrap()["name"], "npm");
    download_resumable(url, &file, None).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(value["name"], "npm");
}

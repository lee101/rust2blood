//! ABI adapter to rustls. Keep the actual TLS provider and the consumer in
//! the same final link. Another executable has its own provider registry.
use rustls::{SignatureScheme, crypto::CryptoProvider};
use std::sync::OnceLock;

/// Whether this adapter installed the process default on the first call.
/// Never replace a default selected by the embedding application.
#[unsafe(no_mangle)]
pub extern "C" fn r2b_rustls_install_aws_lc_once() -> u8 {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    u8::from(*INSTALLED.get_or_init(|| {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .is_ok()
    }))
}

#[unsafe(no_mangle)]
pub extern "C" fn r2b_rustls_has_default() -> u8 {
    u8::from(CryptoProvider::get_default().is_some())
}

#[unsafe(no_mangle)]
pub extern "C" fn r2b_rustls_supports(scheme: u16) -> u8 {
    u8::from(CryptoProvider::get_default().is_some_and(|p| {
        p.signature_verification_algorithms
            .supported_schemes()
            .contains(&SignatureScheme::from(scheme))
    }))
}

#[test]
fn preserves_host_provider() {
    let host = rustls::crypto::aws_lc_rs::default_provider();
    host.install_default().unwrap();
    let provider = CryptoProvider::get_default().unwrap();
    assert_eq!(r2b_rustls_install_aws_lc_once(), 0);
    assert!(std::sync::Arc::ptr_eq(
        provider,
        CryptoProvider::get_default().unwrap()
    ));
    assert_eq!(
        r2b_rustls_supports(u16::from(SignatureScheme::ECDSA_NISTP521_SHA512)),
        1
    );
    assert_eq!(u16::from(SignatureScheme::ECDSA_NISTP521_SHA512), 0x0603);
}

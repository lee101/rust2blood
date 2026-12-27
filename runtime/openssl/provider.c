// Standalone Blood TLS backend. There is no Rust process registry in this link.
// The context is published once, then shared read-only for the process lifetime.
#include <openssl/ssl.h>
#include <openssl/evp.h>
#include <openssl/x509v3.h>
#include <pthread.h>
#include <stdint.h>
#include <string.h>

#if OPENSSL_VERSION_MAJOR != 3
#error "This backend requires OpenSSL 3"
#endif

static pthread_once_t once = PTHREAD_ONCE_INIT;
static SSL_CTX *context;
static int p521;

static int supports_p521(SSL_CTX *ctx) {
    // Check both the TLS signature list and the active EVP provider policy.
    SSL *probe = SSL_new(ctx);
    EVP_PKEY *key = EVP_PKEY_Q_keygen(NULL, NULL, "EC", "P-521");
    EVP_MD_CTX *verify = EVP_MD_CTX_new();
    int supported = probe && key && verify &&
        SSL_set1_sigalgs_list(probe, "ecdsa_secp521r1_sha512") == 1 &&
        EVP_DigestVerifyInit_ex(verify, NULL, "SHA512", NULL, NULL, key, NULL) == 1;
    EVP_MD_CTX_free(verify);
    EVP_PKEY_free(key);
    SSL_free(probe);
    return supported;
}

static void initialize(void) {
    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    if (!ctx) return;
    SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
    if (SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION) != 1 ||
        SSL_CTX_set_default_verify_paths(ctx) != 1) {
        SSL_CTX_free(ctx);
        return;
    }
    p521 = supports_p521(ctx);
    context = ctx;
}

uint8_t r2b_openssl_initialize(void) {
    return pthread_once(&once, initialize) == 0 && context != NULL;
}

uint8_t r2b_openssl_supports(uint16_t scheme) {
    return scheme == 0x0603 && r2b_openssl_initialize() && p521;
}

// Receives an already validated DNS name. The transport owns the returned SSL.
// Set SNI and certificate name validation together before exposing the session.
SSL *r2b_openssl_client(const char *dns) {
    if (!dns || !*dns || strlen(dns) > 253 || !r2b_openssl_supports(0x0603)) return NULL;
    SSL *session = SSL_new(context);
    if (!session || SSL_set1_host(session, dns) != 1 ||
        SSL_set_tlsext_host_name(session, dns) != 1) {
        SSL_free(session);
        return NULL;
    }
    SSL_set_hostflags(session, X509_CHECK_FLAG_NEVER_CHECK_SUBJECT | X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS);
    SSL_set_connect_state(session);
    return session;
}

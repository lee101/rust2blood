// Offline TLS 1.3 interop test. The key, certificate and records stay in memory.
#include <openssl/err.h>
#include <openssl/ssl.h>
#include <openssl/x509v3.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern uint8_t r2b_openssl_initialize(void);
extern uint8_t r2b_openssl_supports(uint16_t);
extern SSL *r2b_openssl_client(const char *);

#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "failed at line %d: %s\n", __LINE__, #expr); \
    ERR_print_errors_fp(stderr); exit(1); } } while (0)

static void *initialize(void *unused) {
    (void)unused;
    CHECK(r2b_openssl_initialize() && r2b_openssl_supports(0x0603));
    CHECK(!r2b_openssl_supports(0xffff));
    return NULL;
}

static X509 *make_cert(EVP_PKEY *key) {
    X509 *cert = X509_new();
    CHECK(cert && X509_set_version(cert, 2));
    CHECK(ASN1_INTEGER_set(X509_get_serialNumber(cert), 1));
    CHECK(X509_gmtime_adj(X509_getm_notBefore(cert), -60));
    CHECK(X509_gmtime_adj(X509_getm_notAfter(cert), 600));
    CHECK(X509_set_pubkey(cert, key));
    X509_NAME *subject = X509_get_subject_name(cert);
    CHECK(X509_NAME_add_entry_by_txt(subject, "CN", MBSTRING_ASC,
        (const unsigned char *)"wrong.test", -1, -1, 0));
    CHECK(X509_set_issuer_name(cert, subject));
    X509_EXTENSION *san = X509V3_EXT_conf_nid(NULL, NULL, NID_subject_alt_name, "DNS:local.test");
    CHECK(san && X509_add_ext(cert, san, -1));
    X509_EXTENSION_free(san);
    CHECK(X509_sign(cert, key, EVP_sha512()) > 0);
    return cert;
}

static void handshake(SSL_CTX *server_ctx, X509 *trusted, const char *host, long expected) {
    SSL *client = r2b_openssl_client(host);
    SSL *server = SSL_new(server_ctx);
    CHECK(client && server && (SSL_get_verify_mode(client) & SSL_VERIFY_PEER));
    CHECK(SSL_get_min_proto_version(client) == TLS1_2_VERSION);
    if (trusted) {
        X509_STORE *store = X509_STORE_new();
        CHECK(store && X509_STORE_add_cert(store, trusted));
        CHECK(SSL_set1_verify_cert_store(client, store));
        X509_STORE_free(store);
    }
    BIO *left = NULL, *right = NULL;
    CHECK(BIO_new_bio_pair(&left, 0, &right, 0) == 1);
    SSL_set_bio(client, left, left);
    SSL_set_bio(server, right, right);
    SSL_set_accept_state(server);
    int rejected = 0;
    for (int i = 0; i < 32 && !rejected; i++) {
        SSL *peer = i % 2 == 0 ? client : server;
        ERR_clear_error();
        int result = SSL_do_handshake(peer);
        if (result != 1) {
            int error = SSL_get_error(peer, result);
            if (error != SSL_ERROR_WANT_READ && error != SSL_ERROR_WANT_WRITE) {
                CHECK(peer == client && error == SSL_ERROR_SSL);
                rejected = 1;
            }
        }
        if (SSL_is_init_finished(client) && SSL_is_init_finished(server)) break;
    }
    CHECK(SSL_get_verify_result(client) == expected);
    if (expected == X509_V_OK) {
        CHECK(!rejected && SSL_is_init_finished(client) && SSL_is_init_finished(server));
        CHECK(SSL_version(client) == TLS1_3_VERSION);
        const char *sni = SSL_get_servername(server, TLSEXT_NAMETYPE_host_name);
        CHECK(sni && strcmp(sni, host) == 0);
        char buffer[4];
        CHECK(SSL_write(client, "test", 4) == 4);
        CHECK(SSL_read(server, buffer, sizeof(buffer)) == 4 && !memcmp(buffer, "test", 4));
    } else {
        CHECK(rejected && !SSL_is_init_finished(client));
    }
    SSL_free(client);
    SSL_free(server);
    ERR_clear_error();
}

int main(void) {
    pthread_t threads[8];
    for (int i = 0; i < 8; i++) CHECK(!pthread_create(&threads[i], NULL, initialize, NULL));
    for (int i = 0; i < 8; i++) CHECK(!pthread_join(threads[i], NULL));
    CHECK(!r2b_openssl_client(NULL) && !r2b_openssl_client(""));
    EVP_PKEY *key = EVP_PKEY_Q_keygen(NULL, NULL, "EC", "P-521");
    CHECK(key);
    X509 *cert = make_cert(key);
    SSL_CTX *server = SSL_CTX_new(TLS_server_method());
    CHECK(server && SSL_CTX_set_min_proto_version(server, TLS1_3_VERSION));
    CHECK(SSL_CTX_set1_sigalgs_list(server, "ecdsa_secp521r1_sha512") == 1);
    CHECK(SSL_CTX_use_certificate(server, cert) == 1);
    CHECK(SSL_CTX_use_PrivateKey(server, key) == 1);
    handshake(server, cert, "local.test", X509_V_OK);
    handshake(server, cert, "wrong.test", X509_V_ERR_HOSTNAME_MISMATCH);
    handshake(server, NULL, "local.test", X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT);
    SSL_CTX_free(server);
    X509_free(cert);
    EVP_PKEY_free(key);
    puts("Concurrent initialization and P-521 handshake, name and trust checks passed");
}

// Picacho patch 0003: Encrypted ClientHello (RFC 9849), with the few libssl
// functions neither the openssl nor the openssl-sys crate binds. Compiled
// against OpenSSL 4.0 or later (`have_ech`, build.rs); without it,
// `supported` is false and nothing is offered.
use super::Certificate;
use openssl::ssl::{self, SslRef};

/// What an authenticated rejection said (`crate::EchRejection`).
#[derive(Clone)]
pub struct Rejection {
    pub public_name: String,
    pub certificate: Certificate,
    pub retry_configs: Option<Vec<u8>>,
}

impl std::fmt::Debug for Rejection {
    fn fmt(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
        fmt.write_str(&self.public_name)
    }
}

pub use backend::{accepted, grease, offer, rejection, supported, usable};

#[cfg(have_ech)]
mod backend {
    use super::*;
    use crate::ech_configs;
    use foreign_types::ForeignTypeRef;
    use openssl::error::ErrorStack;
    use openssl::ssl::{Ssl, SslContext, SslMethod, SslVerifyMode, SslVersion};
    use openssl::x509::X509VerifyResult;
    use openssl_sys as ffi;
    use std::ffi::{CStr, CString};
    use std::os::raw::{c_char, c_int, c_uchar, c_void};
    use std::ptr;

    // <openssl/err.h>, <openssl/sslerr.h>, <openssl/ssl.h> and
    // <openssl/ech.h>.
    const ERR_LIB_SSL: c_int = 20;
    const SSL_R_ECH_REQUIRED: c_int = 424;
    const SSL_OP_ECH_GREASE: u64 = 1 << 37;
    const SSL_ECH_STATUS_SUCCESS: c_int = 1;
    // Accepted, by a server whose certificate didn't verify.
    const SSL_ECH_STATUS_BAD_NAME: c_int = -102;

    extern "C" {
        fn SSL_set1_ech_config_list(ssl: *mut ffi::SSL, ecl: *const u8, ecl_len: usize) -> c_int;
        fn SSL_ech_get1_retry_config(
            ssl: *mut ffi::SSL,
            ec: *mut *mut c_uchar,
            eclen: *mut usize,
        ) -> c_int;
        fn SSL_ech_get1_status(
            ssl: *mut ffi::SSL,
            inner_sni: *mut *mut c_char,
            outer_sni: *mut *mut c_char,
        ) -> c_int;
        fn SSL_set_options(ssl: *mut ffi::SSL, options: u64) -> u64;
    }

    pub fn supported() -> bool {
        true
    }

    /// Offers ECH with the first of `list`'s configurations this library can
    /// use, by the server's preference. OpenSSL refuses a whole list for one
    /// configuration it can't use, where RFC 9849 has it ignored, so each is
    /// given on its own. False where none is usable, `ssl` left as it was.
    pub fn offer(ssl: &mut SslRef, list: &[u8]) -> Result<bool, ErrorStack> {
        for config in ech_configs::suitable(list) {
            let set =
                unsafe { SSL_set1_ech_config_list(ssl.as_ptr(), config.as_ptr(), config.len()) };
            if set == 1 {
                // RFC 9849 section 6.1: the inner ClientHello must not offer
                // TLS 1.2, and OpenSSL gives both the same versions.
                ssl.set_min_proto_version(Some(SslVersion::TLS1_3))?;
                return Ok(true);
            }
            drop(ErrorStack::get());
        }
        Ok(false)
    }

    pub fn grease(ssl: &mut SslRef) {
        unsafe {
            SSL_set_options(ssl.as_ptr(), SSL_OP_ECH_GREASE);
        }
    }

    pub fn usable(list: &[u8]) -> bool {
        let Ok(context) = SslContext::builder(SslMethod::tls_client()) else {
            return false;
        };
        Ssl::new(&context.build()).is_ok_and(|mut ssl| offer(&mut ssl, list).unwrap_or(false))
    }

    /// The status, and the outer ClientHello's name.
    fn status(ssl: &SslRef) -> (c_int, Option<String>) {
        let mut inner: *mut c_char = ptr::null_mut();
        let mut outer: *mut c_char = ptr::null_mut();
        unsafe {
            let status = SSL_ech_get1_status(ssl.as_ptr(), &mut inner, &mut outer);
            let name = (!outer.is_null())
                .then(|| CStr::from_ptr(outer).to_str().ok().map(str::to_owned))
                .flatten();
            ffi::OPENSSL_free(inner.cast::<c_void>());
            ffi::OPENSSL_free(outer.cast::<c_void>());
            drop(ErrorStack::get());
            (status, name)
        }
    }

    pub fn accepted(ssl: &SslRef) -> bool {
        matches!(
            status(ssl).0,
            SSL_ECH_STATUS_SUCCESS | SSL_ECH_STATUS_BAD_NAME
        )
    }

    /// The rejection behind a failed handshake, only where the server
    /// authenticated itself for the public name (RFC 9849 section 6.1.7) and
    /// finished the handshake. Anything else is a plain failure.
    pub fn rejection(ssl: &SslRef, error: &ssl::Error) -> Option<Rejection> {
        let required = error
            .ssl_error()?
            .errors()
            .iter()
            .any(|e| e.library_code() == ERR_LIB_SSL && e.reason_code() == SSL_R_ECH_REQUIRED);
        // A connector that doesn't verify can't vouch for the public name.
        if !required || !ssl.verify_mode().contains(SslVerifyMode::PEER) {
            return None;
        }
        // OpenSSL also gives this reason for a bad ServerHello, before any
        // certificate, when the verify result still says OK.
        let certificate = ssl.peer_certificate()?;
        if ssl.verify_result() != X509VerifyResult::OK {
            return None;
        }
        let public_name = status(ssl).1?;
        // RFC 9525's identity check: never the common name.
        let name = CString::new(public_name.as_str()).ok()?;
        let named = unsafe {
            ffi::X509_check_host(
                certificate.as_ptr(),
                name.as_ptr(),
                public_name.len(),
                ffi::X509_CHECK_FLAG_NEVER_CHECK_SUBJECT
                    | ffi::X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS,
                ptr::null_mut(),
            )
        };
        if named != 1 {
            return None;
        }
        let mut configs: *mut c_uchar = ptr::null_mut();
        let mut len = 0;
        let read = unsafe { SSL_ech_get1_retry_config(ssl.as_ptr(), &mut configs, &mut len) };
        if read != 1 {
            // Sent, but OpenSSL can't read them: not the absence that says
            // ECH is off.
            drop(ErrorStack::get());
            return None;
        }
        let retry_configs = (!configs.is_null()).then(|| unsafe {
            let copy = std::slice::from_raw_parts(configs, len).to_vec();
            ffi::OPENSSL_free(configs.cast::<c_void>());
            copy
        });
        Some(Rejection {
            public_name,
            certificate: Certificate(certificate),
            retry_configs,
        })
    }
}

#[cfg(not(have_ech))]
mod backend {
    use super::*;
    use openssl::error::ErrorStack;

    pub fn supported() -> bool {
        false
    }
    pub fn offer(_: &mut SslRef, _: &[u8]) -> Result<bool, ErrorStack> {
        Ok(false)
    }
    pub fn grease(_: &mut SslRef) {}
    pub fn usable(_: &[u8]) -> bool {
        false
    }
    pub fn accepted(_: &SslRef) -> bool {
        false
    }
    pub fn rejection(_: &SslRef, _: &ssl::Error) -> Option<Rejection> {
        None
    }
}

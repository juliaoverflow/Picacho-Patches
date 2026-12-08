//! The `hmac-secret` extension through Windows' WebAuthn API (webauthn.dll).
//!
//! Since Windows 10 1903, programs without administrator rights can't reach
//! security keys over USB HID directly: webauthn.dll does it, in its own
//! dialog. API version 3 (Windows 10 21H2, Windows 11) takes `hmac-secret`
//! salts with a GetAssertion request (options version 6,
//! `pHmacSecretSaltValues`) and returns its outputs (assertion version 3,
//! `pHmacSecret`).
//!
//! Without the `WEBAUTHN_AUTHENTICATOR_HMAC_SECRET_VALUES_FLAG` flag (which
//! only privileged callers may set), Windows treats the salts as WebAuthn
//! PRF inputs: the authenticator gets `SHA-256("WebAuthn PRF" || 0x00 ||
//! input)`. Callers that want the same output as a direct CTAP2
//! `hmac-secret` request ([crate::ctap2::Ctap20Authenticator::get_hmac_secret])
//! must hash their salts that way there.
//!
//! The binding (windows 0.41) predates these fields, so the extended
//! structures are declared here from `webauthn.h`; each starts with the
//! binding's structure, whose C layout the additional fields follow.
//!
//! ## References
//!
//! * [`webauthn.h`](https://github.com/microsoft/webauthn/blob/master/webauthn.h)
use std::{
    slice::from_raw_parts,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crypto_glue::zeroize::Zeroizing;
use webauthn_rs_proto::{
    AllowCredentials, PubKeyCredParams, RelyingParty, RequestRegistrationExtensions, User,
    UserVerificationPolicy,
};
use windows::{
    core::{GUID, HRESULT, HSTRING},
    Win32::{Foundation::BOOL, Networking::WindowsWebServices::*},
};

use super::{
    attachment_to_native,
    clientdata::WinClientData,
    cose::WinCoseCredentialParameters,
    credential::WinCredentialList,
    extensions::{
        native_to_registration_extensions, WinExtensionMakeCredentialRequest, WinExtensionsRequest,
    },
    gui::Window,
    native::{WinPtr, WinWrapper},
    rp::WinRpEntityInformation,
    user::WinUserEntityInformation,
    user_verification_to_native, Win10,
};
use crate::{
    error::{CtapError, WebauthnCError},
    util::{creation_to_clientdata, get_to_clientdata},
    Url,
};

/// `WEBAUTHN_API_VERSION_3`: the first with `hmac-secret` on GetAssertion.
const HMAC_SECRET_API: u32 = 3;
/// `WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_6`.
const GET_ASSERTION_OPTIONS_VERSION_6: u32 = 6;
/// `WEBAUTHN_ASSERTION_VERSION_3`: the first with `pHmacSecret`.
const ASSERTION_VERSION_3: u32 = 3;
/// `WEBAUTHN_CREDENTIAL_ATTESTATION_VERSION_2`: the first with `Extensions`.
const ATTESTATION_VERSION_2: u32 = 2;
/// The longest credential ID CTAP allows.
const MAX_CREDENTIAL_ID: usize = 1023;
/// `authenticatorData`'s `UV` flag.
const FLAG_UV: u8 = 0x04;

/// `WEBAUTHN_HMAC_SECRET_SALT`.
#[repr(C)]
struct HmacSecretSalt {
    cb_first: u32,
    pb_first: *mut u8,
    cb_second: u32,
    pb_second: *mut u8,
}

/// `WEBAUTHN_CRED_WITH_HMAC_SECRET_SALT`.
#[repr(C)]
struct CredWithHmacSecretSalt {
    cb_cred_id: u32,
    pb_cred_id: *mut u8,
    p_hmac_secret_salt: *mut HmacSecretSalt,
}

/// `WEBAUTHN_HMAC_SECRET_SALT_VALUES`.
#[repr(C)]
struct HmacSecretSaltValues {
    p_global_hmac_salt: *mut HmacSecretSalt,
    c_cred_with_hmac_secret_salt_list: u32,
    p_cred_with_hmac_secret_salt_list: *mut CredWithHmacSecretSalt,
}

/// `WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS`, version 6.
#[repr(C)]
struct GetAssertionOptionsV6 {
    base: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS,
    p_hmac_secret_salt_values: *mut HmacSecretSaltValues,
    b_browser_in_private_mode: BOOL,
}

/// `WEBAUTHN_ASSERTION`, version 3.
#[repr(C)]
struct AssertionV3 {
    base: WEBAUTHN_ASSERTION,
    p_hmac_secret: *mut HmacSecretSalt,
}

/// What a security key worked out through Windows for a PRF input (or two).
pub struct WinHmacSecretOutput {
    /// The credential that answered.
    pub credential_id: Vec<u8>,
    /// The output for the first input.
    pub output1: Zeroizing<[u8; 32]>,
    /// The output for the second input, when one was given.
    pub output2: Option<Zeroizing<[u8; 32]>>,
    /// Whether the authenticator verified the user (its `UV` flag).
    pub user_verified: bool,
}

impl std::fmt::Debug for WinHmacSecretOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WinHmacSecretOutput")
            .field("credential_id", &self.credential_id)
            .field("user_verified", &self.user_verified)
            .finish_non_exhaustive()
    }
}

/// A credential made with `hmac-secret` on.
#[derive(Debug, Clone)]
pub struct WinHmacSecretCredential {
    pub credential_id: Vec<u8>,
    /// Whether the authenticator verified the user making it.
    pub user_verified: bool,
}

/// Whether this Windows' WebAuthn API passes `hmac-secret` through.
pub fn supports_hmac_secret() -> bool {
    Win10::api_version() >= HMAC_SECRET_API
}

/// The library's error for webauthn.dll's `hr`.
pub(super) fn from_hresult(hr: HRESULT) -> WebauthnCError {
    const NTE_USER_CANCELLED: i32 = 0x8009_0036_u32 as i32;
    const NTE_NOT_FOUND: i32 = 0x8009_0011_u32 as i32;
    const NTE_NOT_SUPPORTED: i32 = 0x8009_0029_u32 as i32;
    const NTE_INVALID_PARAMETER: i32 = 0x8009_0027_u32 as i32;
    const HRESULT_TIMEOUT: i32 = 0x8007_05B4_u32 as i32;
    match hr.0 {
        NTE_USER_CANCELLED => WebauthnCError::Cancelled,
        NTE_NOT_FOUND => WebauthnCError::Ctap(CtapError::Ctap2NoCredentials),
        NTE_NOT_SUPPORTED => WebauthnCError::NotSupported,
        HRESULT_TIMEOUT => WebauthnCError::Ctap(CtapError::Ctap2UserActionTimeout),
        NTE_INVALID_PARAMETER => WebauthnCError::Internal,
        other => {
            error!("webauthn.dll: {other:#x}");
            WebauthnCError::Internal
        }
    }
}

/// Runs `call` (one webauthn.dll operation, with cancellation id `id`),
/// cancelling it from another thread once `cancel` is set.
pub(super) fn cancellable<T>(
    id: Option<GUID>,
    cancel: Option<&AtomicBool>,
    call: impl FnOnce() -> T,
) -> T {
    let (Some(id), Some(cancel)) = (id, cancel) else {
        return call();
    };
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Acquire) {
                if cancel.load(Ordering::Relaxed) {
                    // SAFETY: `id` is a GUID WebAuthNGetCancellationId gave.
                    let _ = unsafe { WebAuthNCancelCurrentOperation(&id) };
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let out = call();
        done.store(true, Ordering::Release);
        out
    })
}

/// A cancellation id for the next operation, where the API gives one.
pub(super) fn cancellation_id() -> Option<GUID> {
    // SAFETY: no arguments; returns a value.
    unsafe { WebAuthNGetCancellationId() }.ok()
}

/// Bytes Windows returned, checked for length.
///
/// # Safety
/// `ptr` must point to `len` readable bytes, or be null.
unsafe fn bytes<'a>(ptr: *const u8, len: u32, most: usize) -> Option<&'a [u8]> {
    if ptr.is_null() || len == 0 || len as usize > most {
        None
    } else {
        Some(from_raw_parts(ptr, len as usize))
    }
}

/// Makes a non-discoverable credential with `hmac-secret` on, on a security
/// key (not Windows Hello itself), through Windows' dialog.
///
/// Returns [`WebauthnCError::NotSupported`] when the key made it without
/// the extension.
pub fn make_hmac_secret_credential(
    origin: Url,
    rp: RelyingParty,
    user: User,
    user_verification: UserVerificationPolicy,
    timeout_ms: u32,
    cancel: Option<&AtomicBool>,
) -> Result<WinHmacSecretCredential, WebauthnCError> {
    let hwnd = Window::new()?;
    let challenge = random_challenge();
    let rp = WinRpEntityInformation::new(rp)?;
    let user = WinUserEntityInformation::new(user)?;
    let params = WinCoseCredentialParameters::new(vec![
        PubKeyCredParams {
            type_: "public-key".to_owned(),
            alg: -7,
        },
        PubKeyCredParams {
            type_: "public-key".to_owned(),
            alg: -8,
        },
    ])?;
    let clientdata = WinClientData::new(creation_to_clientdata(origin, challenge))?;
    let extensions = WinExtensionsRequest::<WinExtensionMakeCredentialRequest>::new(RequestRegistrationExtensions {
        hmac_create_secret: Some(true),
        ..Default::default()
    })?;
    let mut id = cancellation_id();
    let options = WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_MAKE_CREDENTIAL_OPTIONS_CURRENT_VERSION,
        dwTimeoutMilliseconds: timeout_ms,
        CredentialList: WEBAUTHN_CREDENTIALS {
            cCredentials: 0,
            pCredentials: std::ptr::null_mut(),
        },
        Extensions: *extensions.native_ptr(),
        dwAuthenticatorAttachment: attachment_to_native(Some(
            webauthn_rs_proto::AuthenticatorAttachment::CrossPlatform,
        )),
        bRequireResidentKey: false.into(),
        dwUserVerificationRequirement: user_verification_to_native(Some(&user_verification)),
        dwAttestationConveyancePreference: 0,
        dwFlags: 0,
        pCancellationId: match &mut id {
            Some(g) => g as *mut GUID,
            None => std::ptr::null_mut(),
        },
        pExcludeCredentialList: std::ptr::null_mut(),
        dwEnterpriseAttestation: 0,
        dwLargeBlobSupport: 0,
        bPreferResidentKey: false.into(),
    };
    let result = cancellable(id, cancel, || unsafe {
        // SAFETY: every pointer is to a value alive until this returns.
        WebAuthNAuthenticatorMakeCredential(
            &hwnd,
            rp.native_ptr(),
            user.native_ptr(),
            params.native_ptr(),
            clientdata.native_ptr(),
            Some(&options),
        )
    });
    drop(extensions);
    drop(hwnd);
    let ptr = result.map_err(|e| from_hresult(e.code()))?;
    // SAFETY: webauthn.dll's attestation, freed as it asks.
    let a = unsafe { WinPtr::new(ptr, |a| WebAuthNFreeCredentialAttestation(Some(a))) }
        .ok_or(WebauthnCError::Internal)?;
    // SAFETY: lengths as Windows gives them, checked.
    let credential_id = unsafe { bytes(a.pbCredentialId, a.cbCredentialId, MAX_CREDENTIAL_ID) }
        .ok_or(WebauthnCError::InvalidMessageLength)?
        .to_vec();
    let auth_data = unsafe { bytes(a.pbAuthenticatorData, a.cbAuthenticatorData, 0xffff) }
        .ok_or(WebauthnCError::MessageTooShort)?;
    if auth_data.len() < 37 {
        return Err(WebauthnCError::MessageTooShort);
    }
    if a.dwVersion < ATTESTATION_VERSION_2 {
        return Err(WebauthnCError::NotSupported);
    }
    let extensions = native_to_registration_extensions(&a.Extensions)?;
    if extensions.hmac_secret != Some(true) {
        return Err(WebauthnCError::NotSupported);
    }
    Ok(WinHmacSecretCredential {
        credential_id,
        user_verified: auth_data[32] & FLAG_UV != 0,
    })
}

/// Asks one of `credentials` for its `hmac-secret` of PRF inputs `input1`
/// (and `input2`), through Windows' dialog.
#[allow(clippy::too_many_arguments)]
pub fn get_hmac_secret(
    origin: Url,
    rp_id: &str,
    credentials: Vec<Vec<u8>>,
    input1: &[u8; 32],
    input2: Option<&[u8; 32]>,
    user_verification: UserVerificationPolicy,
    timeout_ms: u32,
    cancel: Option<&AtomicBool>,
) -> Result<WinHmacSecretOutput, WebauthnCError> {
    if !supports_hmac_secret() {
        return Err(WebauthnCError::NotSupported);
    }
    if credentials.is_empty()
        || credentials
            .iter()
            .any(|c| c.is_empty() || c.len() > MAX_CREDENTIAL_ID)
    {
        return Err(WebauthnCError::Internal);
    }
    let only = (credentials.len() == 1).then(|| credentials[0].clone());
    let hwnd = Window::new()?;
    let rp_id: HSTRING = rp_id.into();
    let challenge = random_challenge();
    let clientdata = WinClientData::new(get_to_clientdata(origin, challenge))?;
    let allow = WinCredentialList::new(
        credentials
            .into_iter()
            .map(|id| AllowCredentials {
                type_: "public-key".to_owned(),
                id,
                transports: None,
            })
            .collect::<Vec<_>>(),
    )?;
    let mut first = Zeroizing::new(*input1);
    let mut second = Zeroizing::new(input2.copied().unwrap_or([0; 32]));
    let mut salt = HmacSecretSalt {
        cb_first: 32,
        pb_first: first.as_mut_ptr(),
        cb_second: if input2.is_some() { 32 } else { 0 },
        pb_second: if input2.is_some() {
            second.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
    };
    let mut values = HmacSecretSaltValues {
        p_global_hmac_salt: &mut salt,
        c_cred_with_hmac_secret_salt_list: 0,
        p_cred_with_hmac_secret_salt_list: std::ptr::null_mut(),
    };
    let mut app_id_used: BOOL = false.into();
    let mut id = cancellation_id();
    let options = GetAssertionOptionsV6 {
        base: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
            dwVersion: GET_ASSERTION_OPTIONS_VERSION_6,
            dwTimeoutMilliseconds: timeout_ms,
            CredentialList: WEBAUTHN_CREDENTIALS {
                cCredentials: 0,
                pCredentials: std::ptr::null_mut(),
            },
            Extensions: Default::default(),
            dwAuthenticatorAttachment: attachment_to_native(Some(
                webauthn_rs_proto::AuthenticatorAttachment::CrossPlatform,
            )),
            dwUserVerificationRequirement: user_verification_to_native(Some(&user_verification)),
            dwFlags: 0,
            pwszU2fAppId: windows::core::PCWSTR::null(),
            pbU2fAppId: &mut app_id_used,
            pCancellationId: match &mut id {
                Some(g) => g as *mut GUID,
                None => std::ptr::null_mut(),
            },
            pAllowCredentialList: allow.native() as *mut WEBAUTHN_CREDENTIAL_LIST,
            dwCredLargeBlobOperation: 0,
            cbCredLargeBlob: 0,
            pbCredLargeBlob: std::ptr::null_mut(),
        },
        p_hmac_secret_salt_values: &mut values,
        b_browser_in_private_mode: false.into(),
    };
    let result = cancellable(id, cancel, || unsafe {
        // SAFETY: the options are version 6 (`GetAssertionOptionsV6` starts
        // with the binding's structure and follows webauthn.h's layout);
        // every pointer is to a value alive until this returns.
        WebAuthNAuthenticatorGetAssertion(
            &hwnd,
            &rp_id,
            clientdata.native_ptr(),
            Some(&options as *const GetAssertionOptionsV6 as *const _),
        )
    });
    drop(hwnd);
    let ptr = result.map_err(|e| from_hresult(e.code()))?;
    // SAFETY: webauthn.dll's assertion, freed as it asks.
    let a = unsafe { WinPtr::new(ptr, WebAuthNFreeAssertion) }.ok_or(WebauthnCError::Internal)?;
    if a.dwVersion < ASSERTION_VERSION_3 {
        return Err(WebauthnCError::NotSupported);
    }
    // SAFETY: version 3 assertions have `pHmacSecret` after the version 2
    // fields (webauthn.h); `a` points to one.
    let secret = unsafe { (*(ptr as *const AssertionV3)).p_hmac_secret };
    if secret.is_null() {
        // The key gave no secret: it lacks the extension.
        return Err(WebauthnCError::NotSupported);
    }
    // SAFETY: Windows' salt structure, its lengths checked.
    let (out1, out2) = unsafe {
        let s = &*secret;
        let out1 = bytes(s.pb_first, s.cb_first, 32).filter(|b| b.len() == 32);
        let out2 = bytes(s.pb_second, s.cb_second, 32).filter(|b| b.len() == 32);
        (out1, out2)
    };
    let out1 = out1.ok_or(WebauthnCError::InvalidMessageLength)?;
    let mut output1 = Zeroizing::new([0u8; 32]);
    output1.copy_from_slice(out1);
    let output2 = match (input2.is_some(), out2) {
        (true, Some(b)) => {
            let mut o = Zeroizing::new([0u8; 32]);
            o.copy_from_slice(b);
            Some(o)
        }
        (true, None) => return Err(WebauthnCError::InvalidMessageLength),
        (false, _) => None,
    };
    // SAFETY: lengths as Windows gives them, checked.
    let credential_id = unsafe { bytes(a.Credential.pbId, a.Credential.cbId, MAX_CREDENTIAL_ID) }
        .map(<[u8]>::to_vec)
        .or(only)
        .ok_or(WebauthnCError::Cbor)?;
    let auth_data = unsafe { bytes(a.pbAuthenticatorData, a.cbAuthenticatorData, 0xffff) }
        .ok_or(WebauthnCError::MessageTooShort)?;
    if auth_data.len() < 37 {
        return Err(WebauthnCError::MessageTooShort);
    }
    Ok(WinHmacSecretOutput {
        credential_id,
        output1,
        output2,
        user_verified: auth_data[32] & FLAG_UV != 0,
    })
}

/// A random challenge: nothing checks what the key signs.
fn random_challenge() -> Vec<u8> {
    use crypto_glue::rand::Rng;
    let mut b = vec![0u8; 32];
    crypto_glue::rand::rng().fill_bytes(&mut b);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// The extended structures put their fields where webauthn.h's flat
    /// structures have them.
    #[test]
    fn layouts_follow_webauthn_h() {
        assert_eq!(
            offset_of!(GetAssertionOptionsV6, p_hmac_secret_salt_values),
            size_of::<WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS>()
        );
        assert_eq!(
            offset_of!(AssertionV3, p_hmac_secret),
            size_of::<WEBAUTHN_ASSERTION>()
        );
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(size_of::<HmacSecretSalt>(), 32);
            assert_eq!(size_of::<HmacSecretSaltValues>(), 24);
            assert_eq!(size_of::<CredWithHmacSecretSalt>(), 24);
        }
    }
}

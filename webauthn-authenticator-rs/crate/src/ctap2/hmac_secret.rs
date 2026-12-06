//! The `hmac-secret` extension: a per-credential secret the authenticator
//! keeps, from which it derives an HMAC of a salt the platform sends.
//!
//! Applications use it to keep a key that only a particular security key
//! can unwrap (disk and password-manager unlocking, `systemd-cryptenroll`,
//! `ssh-keygen -O`), without the authenticator ever revealing its secret.
//!
//! The salts travel encrypted, and the outputs come back encrypted, with a
//! shared secret from the PIN/UV auth protocol's key agreement (CTAP 2.1
//! §6.5). CTAP 2.1 authenticators keep two secrets per credential, one used
//! when the user was verified and one when they weren't, so a caller must
//! ask the same way each time (the output says which was used,
//! [`HmacSecretOutput::user_verified`]).
//!
//! ## References
//!
//! * CTAP 2.1 [§12.5 HMAC Secret Extension][0]
//!
//! [0]: https://fidoalliance.org/specs/fido-v2.1-ps-20210615/fido-client-to-authenticator-protocol-v2.1-ps-errata-20220621.html#sctn-hmac-secret-extension
use std::collections::BTreeMap;

use crypto_glue::zeroize::Zeroizing;
use serde::Serialize;
use serde_cbor_2::Value;
use webauthn_rs_core::proto::{COSEKey, COSEKeyType};
use webauthn_rs_proto::{AllowCredentials, PubKeyCredParams, RelyingParty, User};

use super::{
    commands::{
        CBORCommand, GetAssertionRequest, GetAssertionResponse, MakeCredentialRequest,
        MakeCredentialResponse, Permissions,
    },
    ctap20::{AuthSession, Ctap20Authenticator},
    pin_uv::PinUvPlatformInterface,
};
use crate::{error::WebauthnCError, transport::Token, ui::UiCallback};
use webauthn_rs_proto::UserVerificationPolicy;

/// The extension's identifier, as `authenticatorGetInfo` lists it.
pub const HMAC_SECRET: &str = "hmac-secret";

/// The longest credential ID CTAP allows (§6.1, `credentialIdLength`
/// is at most 1023).
const MAX_CREDENTIAL_ID: usize = 1023;

/// `authenticatorData` flags (WebAuthn §6.1).
const FLAG_UV: u8 = 0x04;
const FLAG_AT: u8 = 0x40;
const FLAG_ED: u8 = 0x80;

/// What an authenticator derived for a salt (or two) with one of its
/// credentials' `hmac-secret`.
pub struct HmacSecretOutput {
    /// The credential that answered: one of those asked for.
    pub credential_id: Vec<u8>,
    /// HMAC-SHA-256(CredRandom, salt1).
    pub output1: Zeroizing<[u8; 32]>,
    /// HMAC-SHA-256(CredRandom, salt2), when a second salt was sent.
    pub output2: Option<Zeroizing<[u8; 32]>>,
    /// Whether the authenticator verified the user (its `UV` flag), which
    /// on CTAP 2.1 authenticators chooses the secret the outputs come from.
    pub user_verified: bool,
}

impl std::fmt::Debug for HmacSecretOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HmacSecretOutput")
            .field("credential_id", &self.credential_id)
            .field("user_verified", &self.user_verified)
            .finish_non_exhaustive()
    }
}

/// `authenticatorMakeCredential` with extensions (key 0x06), which
/// [MakeCredentialRequest] doesn't carry.
#[derive(Serialize, Debug, Clone)]
#[serde(into = "BTreeMap<u32, Value>")]
struct ExtendedMakeCredential {
    request: MakeCredentialRequest,
    extensions: BTreeMap<Value, Value>,
}

impl From<ExtendedMakeCredential> for BTreeMap<u32, Value> {
    fn from(r: ExtendedMakeCredential) -> Self {
        let mut keys = BTreeMap::from(r.request);
        keys.insert(0x06, Value::Map(r.extensions));
        keys
    }
}

impl CBORCommand for ExtendedMakeCredential {
    const CMD: u8 = 0x01;
    type Response = MakeCredentialResponse;
}

/// `authenticatorGetAssertion` with extensions (key 0x04), which
/// [GetAssertionRequest] doesn't carry.
#[derive(Serialize, Debug, Clone)]
#[serde(into = "BTreeMap<u32, Value>")]
struct ExtendedGetAssertion {
    request: GetAssertionRequest,
    extensions: BTreeMap<Value, Value>,
}

impl From<ExtendedGetAssertion> for BTreeMap<u32, Value> {
    fn from(r: ExtendedGetAssertion) -> Self {
        let mut keys = BTreeMap::from(r.request);
        keys.insert(0x04, Value::Map(r.extensions));
        keys
    }
}

impl CBORCommand for ExtendedGetAssertion {
    const CMD: u8 = 0x02;
    type Response = GetAssertionResponse;
}

/// How a request proves the user was verified: its `options`,
/// `pinUvAuthProtocol` and `pinUvAuthParam`.
type Verification = (Option<BTreeMap<String, bool>>, Option<u32>, Option<Vec<u8>>);

/// The platform's key-agreement key, as the extension's `keyAgreement`
/// (the same special COSE key as `authenticatorClientPIN`'s).
fn platform_key(key: &COSEKey) -> Result<Value, WebauthnCError> {
    let COSEKeyType::EC_EC2(e) = &key.key else {
        return Err(WebauthnCError::Internal);
    };
    Ok(Value::Map(BTreeMap::from([
        (Value::Integer(1), Value::Integer(2)),
        (Value::Integer(3), Value::Integer(-25)),
        (Value::Integer(-1), Value::Integer(1)),
        (Value::Integer(-2), Value::Bytes(e.x.to_vec())),
        (Value::Integer(-3), Value::Bytes(e.y.to_vec())),
    ])))
}

/// The extension outputs in `authenticatorData` (a CBOR map), and its flags.
///
/// `auth_data` is `rpIdHash` (32) `flags` (1) `signCount` (4), then the
/// attested credential data (when `AT`): `aaguid` (16), the credential ID's
/// length (2, big-endian) and the ID, and its public key (CBOR); then the
/// extensions (when `ED`, a CBOR map).
pub(crate) struct ParsedAuthData {
    pub flags: u8,
    pub credential_id: Option<Vec<u8>>,
    pub extensions: Option<BTreeMap<Value, Value>>,
}

pub(crate) fn parse_auth_data(auth_data: &[u8]) -> Result<ParsedAuthData, WebauthnCError> {
    if auth_data.len() < 37 {
        return Err(WebauthnCError::MessageTooShort);
    }
    let flags = auth_data[32];
    let mut rest = &auth_data[37..];
    let mut credential_id = None;
    if flags & FLAG_AT != 0 {
        if rest.len() < 18 {
            return Err(WebauthnCError::MessageTooShort);
        }
        let len = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
        if len == 0 || len > MAX_CREDENTIAL_ID || rest.len() < 18 + len {
            return Err(WebauthnCError::InvalidMessageLength);
        }
        credential_id = Some(rest[18..18 + len].to_vec());
        rest = &rest[18 + len..];
        // The credential's public key: one CBOR item, skipped.
        let mut items = serde_cbor_2::Deserializer::from_slice(rest).into_iter::<Value>();
        match items.next() {
            Some(Ok(Value::Map(_))) => {}
            _ => return Err(WebauthnCError::Cbor),
        }
        let used = items.byte_offset();
        rest = &rest[used..];
    }
    let extensions = if flags & FLAG_ED != 0 {
        match serde_cbor_2::from_slice::<Value>(rest).map_err(|_| WebauthnCError::Cbor)? {
            Value::Map(m) => Some(m),
            _ => return Err(WebauthnCError::Cbor),
        }
    } else if rest.is_empty() {
        None
    } else {
        // Bytes no flag accounts for.
        return Err(WebauthnCError::InvalidMessageLength);
    };
    Ok(ParsedAuthData {
        flags,
        credential_id,
        extensions,
    })
}

impl<T: Token, U: UiCallback> Ctap20Authenticator<'_, T, U> {
    /// Whether the authenticator supports the `hmac-secret` extension.
    pub fn supports_hmac_secret(&self) -> bool {
        self.info
            .extensions
            .as_ref()
            .is_some_and(|e| e.iter().any(|x| x == HMAC_SECRET))
    }

    /// Whether the authenticator can verify its user (it has a PIN set, or
    /// built-in verification such as a fingerprint, or always verifies):
    /// how [`make_hmac_secret_credential`][Self::make_hmac_secret_credential]
    /// and [`get_hmac_secret`][Self::get_hmac_secret] should then be asked.
    pub fn verifies_user(&self) -> bool {
        self.info.get_option("clientPin").unwrap_or_default()
            || self.info.get_option("uv").unwrap_or_default()
            || self.info.get_option("alwaysUv").unwrap_or_default()
    }

    /// Proves the user is verified for a command with `permissions`, or
    /// nothing when `verify` is false.
    async fn hmac_secret_verification(
        &mut self,
        client_data_hash: &[u8],
        permissions: Permissions,
        rp_id: &str,
        verify: bool,
    ) -> Result<Verification, WebauthnCError> {
        if !verify {
            return Ok((None, None, None));
        }
        match self
            .get_pin_uv_auth_session(
                permissions,
                Some(rp_id.to_owned()),
                UserVerificationPolicy::Required,
            )
            .await?
        {
            AuthSession::InterfaceToken(iface, token) => {
                let token = Zeroizing::new(token);
                let param = iface.authenticate(token.as_slice(), client_data_hash)?;
                Ok((None, Some(iface.get_pin_uv_protocol()), Some(param)))
            }
            AuthSession::UvTrue => {
                Ok((Some(BTreeMap::from([("uv".to_owned(), true)])), None, None))
            }
            AuthSession::None => Err(WebauthnCError::UserVerificationRequired),
        }
    }

    /// Makes a non-discoverable credential with `hmac-secret` on, and
    /// returns its ID. With `verify`, the user is verified first (PIN or
    /// built-in), as an authenticator that has a PIN requires.
    ///
    /// Returns [`WebauthnCError::NotSupported`] when the authenticator has
    /// no `hmac-secret`, or made the credential without it.
    pub async fn make_hmac_secret_credential(
        &mut self,
        client_data_hash: Vec<u8>,
        rp: RelyingParty,
        user: User,
        verify: bool,
    ) -> Result<Vec<u8>, WebauthnCError> {
        if !self.supports_hmac_secret() {
            return Err(WebauthnCError::NotSupported);
        }
        let (options, pin_uv_auth_proto, pin_uv_auth_param) = self
            .hmac_secret_verification(
                &client_data_hash,
                Permissions::MAKE_CREDENTIAL,
                &rp.id,
                verify,
            )
            .await?;
        let request = ExtendedMakeCredential {
            request: MakeCredentialRequest {
                client_data_hash,
                rp,
                user,
                pub_key_cred_params: vec![
                    // ES256, then EdDSA: what every FIDO2 key makes.
                    PubKeyCredParams {
                        type_: "public-key".to_owned(),
                        alg: -7,
                    },
                    PubKeyCredParams {
                        type_: "public-key".to_owned(),
                        alg: -8,
                    },
                ],
                exclude_list: vec![],
                options,
                pin_uv_auth_param,
                pin_uv_auth_proto,
                enterprise_attest: None,
            },
            extensions: BTreeMap::from([(Value::Text(HMAC_SECRET.to_owned()), Value::Bool(true))]),
        };
        let ui = self.ui_callback;
        let ret = self.token.transmit(request, ui).await?;
        let Some(Value::Bytes(auth_data)) = ret.auth_data else {
            return Err(WebauthnCError::Cbor);
        };
        let parsed = parse_auth_data(&auth_data)?;
        let credential_id = parsed.credential_id.ok_or(WebauthnCError::Cbor)?;
        let on = parsed
            .extensions
            .as_ref()
            .and_then(|e| e.get(&Value::Text(HMAC_SECRET.to_owned())))
            == Some(&Value::Bool(true));
        if !on {
            return Err(WebauthnCError::NotSupported);
        }
        Ok(credential_id)
    }

    /// Asks one of `credentials` (made by
    /// [`make_hmac_secret_credential`][Self::make_hmac_secret_credential])
    /// for its `hmac-secret` of `salt1` (and `salt2`). With `verify`, the
    /// user is verified (PIN or built-in); without, only their presence
    /// (a touch) is asked for.
    ///
    /// Returns [`WebauthnCError::Ctap`] with `Ctap2NoCredentials` when the
    /// authenticator has none of `credentials`.
    pub async fn get_hmac_secret(
        &mut self,
        client_data_hash: Vec<u8>,
        rp_id: String,
        credentials: Vec<Vec<u8>>,
        salt1: &[u8; 32],
        salt2: Option<&[u8; 32]>,
        verify: bool,
    ) -> Result<HmacSecretOutput, WebauthnCError> {
        if !self.supports_hmac_secret() {
            return Err(WebauthnCError::NotSupported);
        }
        if credentials.is_empty()
            || credentials
                .iter()
                .any(|c| c.is_empty() || c.len() > MAX_CREDENTIAL_ID)
        {
            return Err(WebauthnCError::Internal);
        }
        let (options, pin_uv_auth_proto, pin_uv_auth_param) = self
            .hmac_secret_verification(
                &client_data_hash,
                Permissions::GET_ASSERTION,
                &rp_id,
                verify,
            )
            .await?;

        // The shared secret the salts and outputs are encrypted with.
        let ui = self.ui_callback;
        let iface = PinUvPlatformInterface::select_protocol(self.info.pin_protocols.as_ref())?;
        let agreed = self
            .token
            .transmit(iface.get_key_agreement_cmd(), ui)
            .await?;
        let peer = agreed
            .key_agreement
            .ok_or(WebauthnCError::MissingRequiredField)?;
        let shared = Zeroizing::new(iface.encapsulate(peer)?);

        let mut salts = Zeroizing::new(Vec::with_capacity(64));
        salts.extend_from_slice(salt1);
        if let Some(salt2) = salt2 {
            salts.extend_from_slice(salt2);
        }
        let salt_enc = iface.encrypt(&shared, &salts)?;
        let salt_auth = iface.authenticate(&shared, &salt_enc)?;
        let protocol = iface.get_pin_uv_protocol();
        let mut input = BTreeMap::from([
            (Value::Integer(1), platform_key(iface.public_key())?),
            (Value::Integer(2), Value::Bytes(salt_enc)),
            (Value::Integer(3), Value::Bytes(salt_auth)),
        ]);
        // CTAP 2.1 §12.5: present unless it is protocol one, which CTAP 2.0
        // authenticators assume (and may not accept the key at all).
        if protocol != 1 {
            input.insert(Value::Integer(4), Value::Integer(protocol.into()));
        }

        let asked = credentials.clone();
        let request = ExtendedGetAssertion {
            request: GetAssertionRequest {
                rp_id,
                client_data_hash,
                allow_list: credentials
                    .into_iter()
                    .map(|id| AllowCredentials {
                        type_: "public-key".to_owned(),
                        id,
                        transports: None,
                    })
                    .collect(),
                options,
                pin_uv_auth_param,
                pin_uv_auth_proto,
            },
            extensions: BTreeMap::from([(Value::Text(HMAC_SECRET.to_owned()), Value::Map(input))]),
        };
        let ret = self.token.transmit(request, ui).await?;
        // The credential may go unsaid when only one was allowed (§6.2).
        // One named must be one asked for: the caller picks what to unwrap
        // by it.
        let credential_id = match ret.credential.map(|c| c.id) {
            Some(id) if asked.contains(&id) => id,
            Some(_) => return Err(WebauthnCError::InvalidAssertion),
            None if asked.len() == 1 => asked[0].clone(),
            None => return Err(WebauthnCError::Cbor),
        };
        let auth_data = ret.auth_data.ok_or(WebauthnCError::Cbor)?;
        let parsed = parse_auth_data(&auth_data)?;
        let Some(Value::Bytes(encrypted)) = parsed
            .extensions
            .and_then(|mut e| e.remove(&Value::Text(HMAC_SECRET.to_owned())))
        else {
            return Err(WebauthnCError::NotSupported);
        };
        let plain = Zeroizing::new(iface.decrypt(&shared, &encrypted)?);
        let expected = if salt2.is_some() { 64 } else { 32 };
        if plain.len() != expected {
            return Err(WebauthnCError::InvalidMessageLength);
        }
        let mut output1 = Zeroizing::new([0u8; 32]);
        output1.copy_from_slice(&plain[..32]);
        let output2 = (expected == 64).then(|| {
            let mut o = Zeroizing::new([0u8; 32]);
            o.copy_from_slice(&plain[32..]);
            o
        });
        Ok(HmacSecretOutput {
            credential_id,
            output1,
            output2,
            user_verified: parsed.flags & FLAG_UV != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ctap2::{
            commands::GetInfoResponse,
            pin_uv::{PinUvPlatformInterfaceProtocolOne, PinUvPlatformInterfaceProtocolTwo},
            CtapAuthenticator,
        },
        transport::Token,
        types::{CableRequestType, CableState, EnrollSampleStatus},
    };
    use async_trait::async_trait;
    use crypto_glue::{
        ecdsa_p256,
        hmac_s256::{self, HmacSha256},
        traits::{KeyInit, Mac},
    };
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use webauthn_rs_proto::AuthenticatorTransport;

    #[derive(Debug)]
    struct Quiet;
    impl UiCallback for Quiet {
        fn request_pin(&self) -> Option<String> {
            Some("1234".to_owned())
        }
        fn request_touch(&self) {}
        fn processing(&self) {}
        fn fingerprint_enrollment_feedback(&self, _: u32, _: Option<EnrollSampleStatus>) {}
        fn cable_qr_code(&self, _: CableRequestType, _: String) {}
        fn dismiss_qr_code(&self) {}
        fn cable_status_update(&self, _: CableState) {}
    }

    /// A credential's ID and its secrets without and with UV.
    type Credential = (Vec<u8>, [u8; 32], [u8; 32]);

    /// An authenticator with `hmac-secret`, no PIN, that keeps one
    /// credential's two secrets (with and without UV, as CTAP 2.1 does).
    #[derive(Debug)]
    struct Emulated {
        protocol: u32,
        key: Mutex<Option<PinUvPlatformInterface>>,
        cred: Mutex<Option<Credential>>,
        seen: Mutex<Vec<u8>>,
        /// Answers naming this credential rather than the one it has.
        names: Mutex<Option<Vec<u8>>>,
    }

    impl Emulated {
        fn new(protocol: u32) -> Self {
            Self {
                protocol,
                key: Mutex::new(None),
                cred: Mutex::new(None),
                seen: Mutex::new(vec![]),
                names: Mutex::new(None),
            }
        }
        fn iface(&self) -> PinUvPlatformInterface {
            match self.protocol {
                1 => PinUvPlatformInterface::__new_with_private_key::<
                    PinUvPlatformInterfaceProtocolOne,
                >(ecdsa_p256::new_key())
                .unwrap(),
                _ => PinUvPlatformInterface::__new_with_private_key::<
                    PinUvPlatformInterfaceProtocolTwo,
                >(ecdsa_p256::new_key())
                .unwrap(),
            }
        }
    }

    fn hmac(key: &[u8; 32], msg: &[u8]) -> Vec<u8> {
        let key = hmac_s256::key_from_slice(key).unwrap();
        let mut h = HmacSha256::new(&key);
        h.update(msg);
        h.finalize().into_bytes().to_vec()
    }

    fn cose_from(v: &Value) -> COSEKey {
        use webauthn_rs_core::proto::{COSEAlgorithm, COSEEC2Key, ECDSACurve};
        let Value::Map(m) = v else {
            panic!("not a map")
        };
        let get = |k: i128| match m.get(&Value::Integer(k)) {
            Some(Value::Bytes(b)) => b.clone(),
            _ => panic!("missing {k}"),
        };
        assert_eq!(m.get(&Value::Integer(3)), Some(&Value::Integer(-25)));
        COSEKey {
            type_: COSEAlgorithm::PinUvProtocol,
            key: COSEKeyType::EC_EC2(COSEEC2Key {
                curve: ECDSACurve::SECP256R1,
                x: get(-2).into(),
                y: get(-3).into(),
            }),
        }
    }

    fn auth_data(flags: u8, tail: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 32];
        out.push(flags);
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(tail);
        out
    }

    fn reply(map: BTreeMap<u32, Value>) -> Vec<u8> {
        serde_cbor_2::to_vec(&map).unwrap()
    }

    #[async_trait]
    impl Token for Emulated {
        type Id = ();
        fn get_transport(&self) -> AuthenticatorTransport {
            AuthenticatorTransport::Usb
        }
        async fn transmit_raw<U: UiCallback>(
            &mut self,
            cbor: &[u8],
            _ui: &U,
        ) -> Result<Vec<u8>, WebauthnCError> {
            self.seen.lock().unwrap().push(cbor[0]);
            let body: BTreeMap<u32, Value> = if cbor.len() > 1 {
                serde_cbor_2::from_slice(&cbor[1..]).unwrap()
            } else {
                BTreeMap::new()
            };
            match cbor[0] {
                0x04 => {
                    let info = GetInfoResponse {
                        versions: BTreeSet::from(["FIDO_2_0".to_owned(), "FIDO_2_1".to_owned()]),
                        extensions: Some(vec![HMAC_SECRET.to_owned()]),
                        pin_protocols: Some(vec![self.protocol]),
                        options: Some(BTreeMap::from([
                            ("clientPin".to_owned(), false),
                            ("up".to_owned(), true),
                        ])),
                        ..Default::default()
                    };
                    Ok(serde_cbor_2::to_vec(&info).unwrap())
                }
                0x06 => {
                    let iface = self.iface();
                    let key = platform_key(iface.public_key()).unwrap();
                    *self.key.lock().unwrap() = Some(iface);
                    Ok(reply(BTreeMap::from([(0x01, key)])))
                }
                0x01 => {
                    let Some(Value::Map(ext)) = body.get(&0x06) else {
                        panic!("no extensions")
                    };
                    assert_eq!(
                        ext.get(&Value::Text(HMAC_SECRET.into())),
                        Some(&Value::Bool(true))
                    );
                    let id = vec![7u8; 48];
                    *self.cred.lock().unwrap() = Some((id.clone(), [1; 32], [2; 32]));
                    let mut tail = vec![0u8; 16];
                    tail.extend_from_slice(&(id.len() as u16).to_be_bytes());
                    tail.extend_from_slice(&id);
                    tail.extend(
                        serde_cbor_2::to_vec(&BTreeMap::from([(1i32, 2i32), (3, -7)])).unwrap(),
                    );
                    tail.extend(
                        serde_cbor_2::to_vec(&BTreeMap::from([(HMAC_SECRET, true)])).unwrap(),
                    );
                    Ok(reply(BTreeMap::from([
                        (0x01, Value::Text("none".into())),
                        (0x02, Value::Bytes(auth_data(0x41 | 0x80, &tail))),
                        (0x03, Value::Map(BTreeMap::new())),
                    ])))
                }
                0x02 => {
                    let (id, without_uv, _with_uv) = self.cred.lock().unwrap().clone().unwrap();
                    let Some(Value::Array(allow)) = body.get(&0x03) else {
                        panic!("no allow list")
                    };
                    let listed = allow.iter().any(|a| match a {
                        Value::Map(m) => {
                            m.get(&Value::Text("id".into())) == Some(&Value::Bytes(id.clone()))
                        }
                        _ => false,
                    });
                    if !listed {
                        return Err(WebauthnCError::Ctap(
                            crate::error::CtapError::Ctap2NoCredentials,
                        ));
                    }
                    let Some(Value::Map(ext)) = body.get(&0x04) else {
                        panic!("no extensions")
                    };
                    let Some(Value::Map(input)) = ext.get(&Value::Text(HMAC_SECRET.into())) else {
                        panic!("no hmac-secret input")
                    };
                    assert_eq!(
                        input.get(&Value::Integer(4)).is_some(),
                        self.protocol != 1,
                        "the protocol is named unless it is one"
                    );
                    let guard = self.key.lock().unwrap();
                    let iface = guard.as_ref().unwrap();
                    let shared = iface
                        .encapsulate(cose_from(&input[&Value::Integer(1)]))
                        .unwrap();
                    let Value::Bytes(salt_enc) = &input[&Value::Integer(2)] else {
                        panic!()
                    };
                    let Value::Bytes(salt_auth) = &input[&Value::Integer(3)] else {
                        panic!()
                    };
                    if &iface.authenticate(&shared, salt_enc).unwrap() != salt_auth {
                        return Err(WebauthnCError::Ctap(
                            crate::error::CtapError::Ctap2PinAuthInvalid,
                        ));
                    }
                    let salts = iface.decrypt(&shared, salt_enc).unwrap();
                    let mut out = hmac(&without_uv, &salts[..32]);
                    if salts.len() == 64 {
                        out.extend(hmac(&without_uv, &salts[32..]));
                    }
                    let enc = iface.encrypt(&shared, &out).unwrap();
                    let ext = serde_cbor_2::to_vec(&BTreeMap::from([(
                        Value::Text(HMAC_SECRET.into()),
                        Value::Bytes(enc),
                    )]))
                    .unwrap();
                    let mut answer = BTreeMap::from([
                        (0x02, Value::Bytes(auth_data(0x01 | 0x80, &ext))),
                        (0x03, Value::Bytes(vec![0; 70])),
                    ]);
                    // Named unless it was the only one allowed (§6.2).
                    let named = self.names.lock().unwrap().clone();
                    if allow.len() > 1 || named.is_some() {
                        let id = named.unwrap_or(id);
                        answer.insert(
                            0x01,
                            Value::Map(BTreeMap::from([
                                (Value::Text("id".into()), Value::Bytes(id)),
                                (Value::Text("type".into()), Value::Text("public-key".into())),
                            ])),
                        );
                    }
                    Ok(reply(answer))
                }
                other => panic!("unexpected command {other:#x}"),
            }
        }
        async fn cancel(&mut self) -> Result<(), WebauthnCError> {
            Ok(())
        }
        async fn init(&mut self) -> Result<(), WebauthnCError> {
            Ok(())
        }
        async fn close(&mut self) -> Result<(), WebauthnCError> {
            Ok(())
        }
    }

    fn run(protocol: u32) {
        let ui = Quiet;
        let token = Emulated::new(protocol);
        let mut auth = futures::executor::block_on(CtapAuthenticator::new(token, &ui)).unwrap();
        assert!(auth.supports_hmac_secret());
        assert!(!auth.verifies_user());
        let rp = RelyingParty {
            id: "app:test".into(),
            name: "Test".into(),
        };
        let user = User {
            id: vec![1, 2, 3],
            name: "test".into(),
            display_name: "Test".into(),
        };
        let id = futures::executor::block_on(auth.make_hmac_secret_credential(
            vec![0; 32],
            rp,
            user,
            false,
        ))
        .unwrap();
        assert_eq!(id, vec![7u8; 48]);
        let salt1 = [9u8; 32];
        let salt2 = [8u8; 32];
        let out = futures::executor::block_on(auth.get_hmac_secret(
            vec![0; 32],
            "app:test".into(),
            vec![id.clone()],
            &salt1,
            Some(&salt2),
            false,
        ))
        .unwrap();
        assert_eq!(out.credential_id, id);
        assert!(!out.user_verified);
        assert_eq!(out.output1.to_vec(), hmac(&[1; 32], &salt1));
        assert_eq!(out.output2.unwrap().to_vec(), hmac(&[1; 32], &salt2));
        // The same salt, the same output: what a caller relies on.
        let again = futures::executor::block_on(auth.get_hmac_secret(
            vec![0; 32],
            "app:test".into(),
            vec![vec![1; 16], id],
            &salt1,
            None,
            false,
        ))
        .unwrap();
        assert_eq!(*again.output1, *out.output1);
        assert!(again.output2.is_none());
        // A key without the credential says so.
        let none = futures::executor::block_on(auth.get_hmac_secret(
            vec![0; 32],
            "app:test".into(),
            vec![vec![1; 16]],
            &salt1,
            None,
            false,
        ));
        assert!(matches!(
            none,
            Err(WebauthnCError::Ctap(
                crate::error::CtapError::Ctap2NoCredentials
            ))
        ));
        // An answer naming a credential that wasn't asked for is refused:
        // the caller picks what to unwrap by the credential named.
        *auth.token.names.lock().unwrap() = Some(vec![5; 16]);
        let stray = futures::executor::block_on(auth.get_hmac_secret(
            vec![0; 32],
            "app:test".into(),
            vec![vec![1; 16], vec![7u8; 48]],
            &salt1,
            None,
            false,
        ));
        assert!(matches!(stray, Err(WebauthnCError::InvalidAssertion)));
    }

    #[test]
    fn hmac_secret_with_protocol_one() {
        run(1);
    }

    #[test]
    fn hmac_secret_with_protocol_two() {
        run(2);
    }

    #[test]
    fn auth_data_is_parsed_strictly() {
        assert!(matches!(
            parse_auth_data(&[0; 36]),
            Err(WebauthnCError::MessageTooShort)
        ));
        // Trailing bytes without the ED flag.
        assert!(parse_auth_data(&auth_data(0x01, &[0xa0])).is_err());
        // A credential ID longer than what follows.
        let mut tail = vec![0u8; 16];
        tail.extend_from_slice(&500u16.to_be_bytes());
        tail.extend_from_slice(&[1; 10]);
        assert!(parse_auth_data(&auth_data(0x41, &tail)).is_err());
        // Extensions that aren't a map.
        assert!(parse_auth_data(&auth_data(0x81, &[0x01])).is_err());
        let ok = parse_auth_data(&auth_data(0x05, &[])).unwrap();
        assert_eq!(ok.flags & FLAG_UV, FLAG_UV);
        assert!(ok.extensions.is_none() && ok.credential_id.is_none());
    }
}

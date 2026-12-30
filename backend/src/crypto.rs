//! AES-256-GCM 凭据加密、PKCE S256 摘要与 OpenAI JWKS RS256 ID Token 验签

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    digest::{SHA256, digest},
    signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents},
};
use serde::Deserialize;
use serde_json::Value;

const CIPHER_PREFIX: &str = "v1";

#[derive(Clone)]
pub struct SecretBox {
    key_bytes: [u8; 32],
    pub has_custom_key: bool,
}

impl SecretBox {
    /// 从实例配置中的 `encryptionKey`（`secretFields`）派生 32 字节 AES-256-GCM 密钥；
    /// 若尚未配置，则基于 `instance_id` 派生兜底密钥，并通过 `has_custom_key = false` 在界面提醒用户配置强口令。
    pub fn from_config(custom_secret: Option<&str>, instance_id: &str) -> Self {
        let trimmed = custom_secret.map(str::trim).filter(|s| !s.is_empty());
        let (material, has_custom_key) = match trimmed {
            Some(secret) => (format!("cpr-siwc:v1:secret:{secret}"), true),
            None => (format!("cpr-siwc:v1:instance:{instance_id}"), false),
        };
        let d = digest(&SHA256, material.as_bytes());
        let mut key_bytes = [0u8; 32];
        key_bytes.copy_from_slice(d.as_ref());
        Self {
            key_bytes,
            has_custom_key,
        }
    }

    fn less_safe_key(&self) -> Result<LessSafeKey, String> {
        let unbound = UnboundKey::new(&AES_256_GCM, &self.key_bytes)
            .map_err(|_| "初始化 AES-256-GCM 密钥失败".to_owned())?;
        Ok(LessSafeKey::new(unbound))
    }

    pub fn encrypt(&self, aad_context: &str, plaintext: &[u8]) -> Result<String, String> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|_| "生成加密随机数失败".to_owned())?;
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        let key = self.less_safe_key()?;
        let mut in_out = plaintext.to_vec();
        key.seal_in_place_append_tag(nonce, Aad::from(aad_context.as_bytes()), &mut in_out)
            .map_err(|_| "SIWC 凭据加密失败".to_owned())?;
        Ok(format!(
            "{CIPHER_PREFIX}:{}:{}",
            URL_SAFE_NO_PAD.encode(nonce_bytes),
            URL_SAFE_NO_PAD.encode(in_out)
        ))
    }

    pub fn decrypt(&self, aad_context: &str, encoded: &str) -> Result<Vec<u8>, String> {
        let mut parts = encoded.split(':');
        let version = parts.next().unwrap_or_default();
        let nonce_b64 = parts.next().ok_or_else(|| "SIWC 密文格式无效".to_owned())?;
        let body_b64 = parts.next().ok_or_else(|| "SIWC 密文格式无效".to_owned())?;
        if version != CIPHER_PREFIX || parts.next().is_some() {
            return Err("SIWC 密文版本不支持".to_owned());
        }
        let nonce_vec = URL_SAFE_NO_PAD
            .decode(nonce_b64)
            .map_err(|_| "SIWC 密文 Nonce 无效".to_owned())?;
        let nonce_bytes: [u8; NONCE_LEN] = nonce_vec
            .try_into()
            .map_err(|_| "SIWC 密文 Nonce 长度无效".to_owned())?;
        let mut in_out = URL_SAFE_NO_PAD
            .decode(body_b64)
            .map_err(|_| "SIWC 密文内容解码失败".to_owned())?;
        let key = self.less_safe_key()?;
        let plain = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(aad_context.as_bytes()),
                &mut in_out,
            )
            .map_err(|_| "SIWC 凭据解密失败（请核对插件实例 encryptionKey 是否变更）".to_owned())?;
        Ok(plain.to_vec())
    }
}

pub fn random_base64url(num_bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|_| "生成安全随机串失败".to_owned())?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

pub fn pkce_s256(verifier: &str) -> String {
    let hash = digest(&SHA256, verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(hash.as_ref())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub subject: String,
    pub email: Option<String>,
    pub workspace_id: Option<String>,
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    kid: Option<String>,
    #[serde(default)]
    crit: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct JwksDocument {
    keys: Vec<JwkKey>,
}

#[derive(Deserialize)]
struct JwkKey {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
}

pub fn extract_jwt_kid(id_token: &str) -> Option<String> {
    let header_b64 = id_token.split('.').next()?;
    let bytes = URL_SAFE_NO_PAD.decode(header_b64).ok()?;
    let header: JwtHeader = serde_json::from_slice(&bytes).ok()?;
    header.kid
}

/// 严格校验 OpenAI SIWC `id_token` 的 RS256 签名、`iss`、`aud`（兼容 string/array）、`exp` 与 `nonce`。
pub fn verify_rs256_id_token(
    id_token: &str,
    expected_client_id: &str,
    expected_nonce: Option<&str>,
    jwks_json: &[u8],
    now_secs: i64,
) -> Result<VerifiedIdentity, String> {
    let mut segments = id_token.split('.');
    let header_b64 = segments
        .next()
        .ok_or_else(|| "ID Token 格式错误".to_owned())?;
    let claims_b64 = segments
        .next()
        .ok_or_else(|| "ID Token 格式错误".to_owned())?;
    let sig_b64 = segments
        .next()
        .ok_or_else(|| "ID Token 格式错误".to_owned())?;
    if segments.next().is_some() {
        return Err("ID Token 段数无效".to_owned());
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| "ID Token 头部解码失败".to_owned())?;
    let header: JwtHeader =
        serde_json::from_slice(&header_bytes).map_err(|_| "ID Token 头部解析失败".to_owned())?;
    if header.alg != "RS256" {
        return Err(format!("不支持的 ID Token 签名算法：{}", header.alg));
    }
    if header.crit.as_ref().is_some_and(|c| !c.is_empty()) {
        return Err("ID Token 包含不支持的 crit 头部扩展".to_owned());
    }
    let kid = header
        .kid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ID Token 缺少 kid".to_owned())?;

    let jwks: JwksDocument =
        serde_json::from_slice(jwks_json).map_err(|_| "OpenAI JWKS 解析失败".to_owned())?;
    let mut matching = jwks.keys.iter().filter(|k| {
        k.kty == "RSA"
            && k.kid.as_deref() == Some(kid)
            && k.alg.as_deref().is_none_or(|a| a == "RS256")
            && k.usage.as_deref().is_none_or(|u| u == "sig")
            && k.key_ops
                .as_ref()
                .is_none_or(|ops| ops.iter().any(|op| op == "verify"))
    });
    let jwk = matching
        .next()
        .ok_or_else(|| format!("OpenAI JWKS 中未找到匹配的签名密钥 kid={kid}"))?;
    if matching.next().is_some() {
        return Err(format!("OpenAI JWKS 中存在重复的签名密钥 kid={kid}"));
    }
    let n_bytes = URL_SAFE_NO_PAD
        .decode(jwk.n.as_deref().unwrap_or_default())
        .map_err(|_| "JWKS 公钥模数无效".to_owned())?;
    let e_bytes = URL_SAFE_NO_PAD
        .decode(jwk.e.as_deref().unwrap_or_default())
        .map_err(|_| "JWKS 公钥指数无效".to_owned())?;
    if n_bytes.len() < 256 || e_bytes.is_empty() || e_bytes.len() > 8 {
        return Err("JWKS RSA 公钥参数长度不合法".to_owned());
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| "ID Token 签名解码失败".to_owned())?;
    let signing_input = format!("{header_b64}.{claims_b64}");
    let public_key = RsaPublicKeyComponents {
        n: n_bytes.as_slice(),
        e: e_bytes.as_slice(),
    };
    public_key
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            signing_input.as_bytes(),
            &sig_bytes,
        )
        .map_err(|_| "ID Token RS256 签名校验失败".to_owned())?;

    let claims_bytes = URL_SAFE_NO_PAD
        .decode(claims_b64)
        .map_err(|_| "ID Token 载荷解码失败".to_owned())?;
    let claims: Value =
        serde_json::from_slice(&claims_bytes).map_err(|_| "ID Token 载荷解析失败".to_owned())?;
    validate_id_token_claims(&claims, expected_client_id, expected_nonce, now_secs)
}

pub(crate) fn validate_id_token_claims(
    claims: &Value,
    expected_client_id: &str,
    expected_nonce: Option<&str>,
    now_secs: i64,
) -> Result<VerifiedIdentity, String> {
    let iss = claims["iss"].as_str().unwrap_or_default();
    if iss != "https://auth.openai.com" {
        return Err("ID Token 签发方不匹配".to_owned());
    }
    let azp = claims["azp"].as_str();
    let aud_ok = match claims.get("aud") {
        Some(Value::String(s)) => s == expected_client_id,
        Some(Value::Array(arr)) => {
            arr.iter().any(|v| v.as_str() == Some(expected_client_id))
                && (arr.len() == 1 || azp.is_some())
        }
        _ => false,
    };
    if !aud_ok || azp.is_some_and(|a| a != expected_client_id) {
        return Err("ID Token aud/azp 与签发 client_id 不匹配".to_owned());
    }
    let exp = claims["exp"]
        .as_i64()
        .ok_or_else(|| "ID Token 缺少有效期 exp".to_owned())?;
    if exp <= now_secs - 60 {
        return Err("ID Token 已过期".to_owned());
    }
    if let Some(nbf) = claims["nbf"].as_i64()
        && nbf > now_secs + 60
    {
        return Err("ID Token 尚未生效（nbf）".to_owned());
    }
    if let Some(iat) = claims["iat"].as_i64()
        && iat > now_secs + 60
    {
        return Err("ID Token 签发时间晚于当前时间（iat）".to_owned());
    }
    if let Some(expected) = expected_nonce {
        let got = claims["nonce"].as_str().unwrap_or_default();
        if got != expected {
            return Err("ID Token nonce 校验不匹配".to_owned());
        }
    }
    let subject = claims["sub"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or_else(|| "ID Token 缺少有效主体 sub".to_owned())?
        .to_owned();
    let email = claims["email"]
        .as_str()
        .or_else(|| claims["https://api.openai.com/profile"]["email"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let workspace_id = claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(VerifiedIdentity {
        subject,
        email,
        workspace_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secret_box_encrypts_decrypts_and_enforces_aad_and_key() {
        let box1 = SecretBox::from_config(Some("super-strong-passphrase-1234"), "inst_1");
        assert!(box1.has_custom_key);
        let ct = box1
            .encrypt("acct_1", b"{\"access_token\":\"tok\"}")
            .unwrap();
        assert!(ct.starts_with("v1:"));
        let plain = box1.decrypt("acct_1", &ct).unwrap();
        assert_eq!(plain, b"{\"access_token\":\"tok\"}");
        // Wrong AAD (cross-account transplant) must fail.
        assert!(box1.decrypt("acct_2", &ct).is_err());
        // Wrong key must fail.
        let box2 = SecretBox::from_config(Some("different-passphrase"), "inst_1");
        assert!(box2.decrypt("acct_1", &ct).is_err());
    }

    #[test]
    fn pkce_s256_matches_rfc7636_vector() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_s256(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn id_token_claims_accept_string_and_array_audience() {
        let claims_str = json!({
            "iss": "https://auth.openai.com",
            "aud": "oaiapp_123",
            "exp": 2000,
            "nonce": "n1",
            "sub": "user-1",
            "email": "a@example.com"
        });
        let id1 = validate_id_token_claims(&claims_str, "oaiapp_123", Some("n1"), 1000).unwrap();
        assert_eq!(id1.subject, "user-1");
        assert_eq!(id1.email.as_deref(), Some("a@example.com"));

        let claims_arr = json!({
            "iss": "https://auth.openai.com",
            "aud": ["other", "oaiapp_123"],
            "azp": "oaiapp_123",
            "exp": 2000,
            "sub": "user-2"
        });
        let id2 = validate_id_token_claims(&claims_arr, "oaiapp_123", None, 1000).unwrap();
        assert_eq!(id2.subject, "user-2");

        // Multi-aud without azp or mismatched azp rejected
        let claims_bad_azp = json!({
            "iss": "https://auth.openai.com",
            "aud": ["other", "oaiapp_123"],
            "exp": 2000,
            "sub": "user-2"
        });
        assert!(validate_id_token_claims(&claims_bad_azp, "oaiapp_123", None, 1000).is_err());

        // Wrong nonce & expired rejected
        assert!(validate_id_token_claims(&claims_str, "oaiapp_123", Some("bad"), 1000).is_err());
        assert!(validate_id_token_claims(&claims_str, "oaiapp_123", Some("n1"), 3000).is_err());
    }
}

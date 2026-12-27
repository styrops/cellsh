//! Takes the login for a cluster out of a kubeconfig. Only reads the file:
//! the cluster is not asked anything, and no command in it is run.

use std::fs;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::Deserialize;

use crate::repository::Result;

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Config {
    #[serde(default)]
    current_context: String,
    #[serde(default)]
    contexts: Vec<Context>,
    #[serde(default)]
    clusters: Vec<Cluster>,
    #[serde(default)]
    users: Vec<User>,
}

#[derive(Deserialize)]
struct Context {
    name: String,
    context: Pair,
}

#[derive(Deserialize)]
struct Pair {
    cluster: String,
    user: String,
}

#[derive(Deserialize)]
struct Cluster {
    name: String,
    cluster: Server,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Server {
    server: String,
    certificate_authority: Option<String>,
    certificate_authority_data: Option<String>,
    #[serde(default)]
    insecure_skip_tls_verify: bool,
}

#[derive(Deserialize)]
struct User {
    name: String,
    user: Secrets,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Secrets {
    token: Option<String>,
    // Not in the style of the others.
    #[serde(rename = "tokenFile")]
    token_file: Option<String>,
    client_certificate: Option<String>,
    client_certificate_data: Option<String>,
    client_key: Option<String>,
    client_key_data: Option<String>,
}

/// The address of the cluster, and the parts of the login.
pub fn read(path: &Path, wanted: Option<&str>) -> Result<(String, Vec<(&'static str, String)>)> {
    let wrong = |error: &str| format!("{}: {error}", path.display());
    let text = fs::read_to_string(path).map_err(|error| wrong(&error.to_string()))?;
    // The error could show what is in the file.
    let config: Config = serde_yaml_ng::from_str(&text).map_err(|_| wrong("this is not a kubeconfig"))?;
    let name = wanted.unwrap_or(&config.current_context);
    let context = config.contexts.iter().find(|context| context.name == name);
    let context = context.ok_or_else(|| wrong(&format!("there is no context {name:?}")))?;
    let Pair { cluster, user } = &context.context;
    let server = config.clusters.iter().find(|one| one.name == *cluster).map(|one| &one.cluster);
    let server = server.ok_or_else(|| wrong(&format!("there is no cluster {cluster:?}")))?;
    let user = config.users.iter().find(|one| one.name == *user).map(|one| &one.user);
    let user = user.ok_or_else(|| wrong("there is no user for the context"))?;
    if server.insecure_skip_tls_verify {
        return Err(wrong("it does not check who the server is, which cellsh always does"));
    }

    let part = |data: &Option<String>, file: &Option<String>| -> Result<Option<String>> {
        if let Some(data) = data {
            let bytes = BASE64_STANDARD.decode(data.trim()).ok();
            let text = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
            return text.map(Some).ok_or_else(|| wrong("a certificate or a key in it cannot be read"));
        }
        let Some(file) = file else { return Ok(None) };
        let file = path.with_file_name(file);
        fs::read_to_string(&file).map(Some).map_err(|error| format!("{}: {error}", file.display()))
    };
    let mut parts = Vec::new();
    let certificate = part(&user.client_certificate_data, &user.client_certificate)?;
    let token = match &user.token {
        Some(token) => Some(token.clone()),
        None => part(&None, &user.token_file)?,
    };
    match (certificate, part(&user.client_key_data, &user.client_key)?, token) {
        (Some(certificate), Some(key), _) => parts.extend([("certificate", certificate), ("key", key)]),
        (_, _, Some(token)) => parts.push(("secret", crate::login::checked_secret(&token)?)),
        _ => {
            return Err(wrong(
                "it has neither a certificate with a key nor a token for this user. cellsh runs no command to get one",
            ));
        }
    }
    let authority = part(&server.certificate_authority_data, &server.certificate_authority)?;
    parts.extend(authority.map(|authority| ("authority", authority)));
    Ok((server.server.trim_end_matches('/').to_string(), parts))
}

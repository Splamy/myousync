use std::{collections::HashMap, path::PathBuf};

use crate::{
    MsJellyfin, MsState,
    dbdata::{DB, PlaylistConfig},
    net::CLIENT,
    playlist_sync::{self, PlaylistTarget},
};
use log::{debug, error};
use rand::distr::{Alphanumeric, SampleString};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum JellyError {
    #[error("request error: {0}")]
    ConnectionError(#[from] reqwest::Error),
    #[error("Auth failed: {0}")]
    AuthFailure(String),
}

const JELLY_AUTH_KEY: &str = "jelly_auth";
const JELLY_DEVICE_ID: &str = "jelly_device";

pub async fn sync_all(s: &MsState) {
    let Some(jelly_config) = &s.config.jellyfin else {
        return;
    };

    let jelly_ctx = match login_jellyfin(jelly_config).await {
        Ok(jelly_ctx) => jelly_ctx,
        Err(err) => {
            error!("Failed to login to jellyfin: {err}");
            playlist_sync::record_all::<JellyfinContext>(&format!("Login failed: {err}"));
            return;
        }
    };

    playlist_sync::sync(s, &jelly_ctx, jelly_config.rewrite_path.as_ref()).await;
}

async fn login_jellyfin(jelly_config: &MsJellyfin) -> Result<JellyfinContext<'_>, JellyError> {
    if let Some(existing_auth) = login_jellyfin_wit_existing_data(jelly_config).await {
        return Ok(existing_auth);
    }

    debug!("No stored jelly auth data, trying to login");

    let auth_data = JellyfinAuthRequest {
        username: jelly_config.user.to_string(),
        pw: jelly_config.password.to_string(),
    };

    let url = format!("{}/Users/AuthenticateByName", jelly_config.server);
    let auth_header = get_auth_header(None);
    let request = CLIENT
        .post(&url)
        .header("Authorization", auth_header)
        .json(&auth_data)
        .send()
        .await?;
    if !request.status().is_success() {
        let response_text = request.text().await?;
        return Err(JellyError::AuthFailure(response_text));
    }
    let response = request.json::<JellyfinAuthResponse>().await?;

    DB.set_key(JELLY_AUTH_KEY, &serde_json::to_string(&response).unwrap());

    let auth_header = get_auth_header(Some(&response));

    Ok(JellyfinContext {
        config: jelly_config,
        auth_header,
    })
}

async fn login_jellyfin_wit_existing_data(
    jelly_config: &MsJellyfin,
) -> Option<JellyfinContext<'_>> {
    let existing_auth = DB.get_key(JELLY_AUTH_KEY)?;
    let Ok(existing_auth) = serde_json::from_str::<JellyfinAuthResponse>(&existing_auth) else {
        debug!("Could not deserialize old jelly auth data");
        DB.delete_key(JELLY_AUTH_KEY);
        return None;
    };
    let auth_header = get_auth_header(Some(&existing_auth));

    let url = format!("{}/Users/Me", jelly_config.server);
    let request = CLIENT
        .get(&url)
        .header("Authorization", &auth_header)
        .send()
        .await;

    let Ok(request) = request else {
        return None;
    };

    if request.status() == StatusCode::UNAUTHORIZED {
        debug!("Old auth seems to have been invalidated, clearing cached data");
        DB.delete_key(JELLY_AUTH_KEY);
        return None;
    } else if !request.status().is_success() {
        let response = request.text().await.ok()?;
        debug!("Failed to get auth status: {response}");
        return None;
    }

    let _response = match request.json::<JellyfinAuthUser>().await {
        Ok(response) => response,
        Err(err) => {
            error!("Failed to parse auth me response: {err}");
            return None;
        }
    };

    debug!("Found valid jelly login data");
    Some(JellyfinContext {
        config: jelly_config,
        auth_header,
    })
}

impl PlaylistTarget for JellyfinContext<'_> {
    const NAME: &'static str = "Jellyfin";

    fn target_playlist(conf: &PlaylistConfig) -> Option<&str> {
        conf.jelly_playlist_id.as_ref().map(AsRef::as_ref)
    }

    async fn library(&self) -> anyhow::Result<HashMap<PathBuf, String>> {
        let items = self
            .get_items(
                "/Items",
                &[
                    ("includeItemTypes", "Audio"),
                    ("fields", "Path"),
                    ("parentId", &self.config.collection),
                    ("recursive", "true"),
                    ("enableImages", "false"),
                    ("filters", "IsNotFolder"),
                    ("locationTypes", "FileSystem"),
                    ("enableTotalRecordCount", "false"),
                ],
            )
            .await?;
        Ok(items
            .into_iter()
            .filter_map(|i| Some((PathBuf::from(i.path?), i.id)))
            .collect())
    }

    async fn playlist_items(&self, playlist_id: &str) -> anyhow::Result<Vec<String>> {
        let items = self
            .get_items(
                &format!("/Playlists/{playlist_id}/Items"),
                &[("enableImages", "false"), ("enableUserData", "false")],
            )
            .await?;
        Ok(items.into_iter().map(|i| i.id).collect())
    }

    async fn replace_playlist(&self, playlist_id: &str, items: &[String]) -> anyhow::Result<()> {
        let url = format!("{}/Playlists/{playlist_id}", self.config.server);
        let request = CLIENT
            .post(&url)
            .json(&JellyfinUpdatePlaylistRequest { ids: items })
            .header("Authorization", &self.auth_header)
            .send()
            .await?;

        let status = request.status();
        if !status.is_success() {
            let response = request.text().await?;
            anyhow::bail!("status {status}: {response}");
        }
        Ok(())
    }
}

impl JellyfinContext<'_> {
    async fn get_items(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> anyhow::Result<Vec<JellyfinItem>> {
        let url = format!("{}{path}", self.config.server);
        let request = CLIENT
            .get(&url)
            .query(query)
            .header("Authorization", &self.auth_header)
            .send()
            .await?;

        let status = request.status();
        if !status.is_success() {
            let response = request.text().await?;
            anyhow::bail!("GET {path} status {status}: {response}");
        }
        Ok(request.json::<JellyfinItemResponse>().await?.items)
    }
}

fn get_auth_header(auth_data: Option<&JellyfinAuthResponse>) -> String {
    // shortcut: Linux-only, use the gethostname crate if non-Linux builds are needed
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").map_or_else(
        |_| "GenericMyousyncDevice".to_string(),
        |h| h.trim().to_string(),
    );

    let device_id = DB.get_key(JELLY_DEVICE_ID).unwrap_or_else(|| {
        let device_id = Alphanumeric.sample_string(&mut rand::rng(), 32);
        DB.set_key(JELLY_DEVICE_ID, &device_id);
        device_id
    });

    let mut params = vec![
        ("Client", "myousync"),
        ("Device", &hostname),
        ("Version", "1.0.0"),
        ("DeviceId", &device_id),
    ];

    if let Some(auth_data) = auth_data {
        params.push(("Token", &auth_data.access_token));
    }

    build_auth_header(&params)
}

fn build_auth_header(params: &[(&str, &str)]) -> String {
    let mut auth_builder: String = r"MediaBrowser ".to_string();
    let mut has_one = false;
    for param in params {
        if has_one {
            auth_builder.push_str(", ");
        }
        has_one = true;
        auth_builder.push_str(param.0);
        auth_builder.push_str("=\"");
        auth_builder.push_str(param.1);
        auth_builder.push('"');
    }
    auth_builder
}

struct JellyfinContext<'a> {
    config: &'a MsJellyfin,
    auth_header: String,
}

// /Items

#[derive(Deserialize)]
#[serde(rename_all(deserialize = "PascalCase"))]
struct JellyfinItemResponse {
    pub items: Vec<JellyfinItem>,
}

#[derive(Deserialize)]
#[serde(rename_all(deserialize = "PascalCase"))]
struct JellyfinItem {
    pub id: String,
    pub path: Option<String>,
}

// Update Playlist

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct JellyfinUpdatePlaylistRequest<'a> {
    pub ids: &'a [String],
}

// /AuthenticateByName

#[derive(Serialize)]
#[serde(rename_all(serialize = "PascalCase"))]
struct JellyfinAuthRequest {
    pub username: String,
    pub pw: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all(serialize = "PascalCase", deserialize = "PascalCase"))]
struct JellyfinAuthResponse {
    pub user: JellyfinAuthUser,
    pub access_token: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all(serialize = "PascalCase", deserialize = "PascalCase"))]
struct JellyfinAuthUser {
    pub id: String,
}

#[cfg(test)]
mod test {
    use super::*;

    // Shapes checked against the Jellyfin 12.4.0 OpenAPI spec.

    #[test]
    fn update_playlist_request_matches_dto() {
        let ids = ["a".to_string(), "b".to_string()];
        let json = serde_json::to_string(&JellyfinUpdatePlaylistRequest { ids: &ids }).unwrap();
        // UpdatePlaylistDto has additionalProperties: false and Name/Users/IsPublic must stay absent.
        assert_eq!(json, r#"{"Ids":["a","b"]}"#);
    }

    #[test]
    fn item_query_result_parses_with_and_without_path() {
        let json = r#"{"Items":[{"Id":"1","Path":"/m/a.mp3","Name":"A"},{"Id":"2"}],"TotalRecordCount":2,"StartIndex":0}"#;
        let res: JellyfinItemResponse = serde_json::from_str(json).unwrap();
        assert_eq!(res.items[0].id, "1");
        assert_eq!(res.items[0].path.as_deref(), Some("/m/a.mp3"));
        assert_eq!(res.items[1].path, None);
    }

    #[test]
    fn auth_request_matches_dto() {
        let json = serde_json::to_string(&JellyfinAuthRequest {
            username: "u".into(),
            pw: "p".into(),
        })
        .unwrap();
        assert_eq!(json, r#"{"Username":"u","Pw":"p"}"#);
    }
}

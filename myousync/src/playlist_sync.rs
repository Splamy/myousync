use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use log::{debug, error, info, warn};

use crate::{
    MsJellyfinRewrite, MsState,
    dbdata::{DB, PlaylistConfig, PlaylistItem, YoutubeVideoId},
    musicfiles,
};

/// A media server we can mirror YouTube playlists to.
pub trait PlaylistTarget {
    const NAME: &'static str;
    /// Server playlist id configured for this YouTube playlist.
    fn target_playlist(conf: &PlaylistConfig) -> Option<&str>;
    /// Every audio item of the library, keyed by the path as the server sees it.
    async fn library(&self) -> anyhow::Result<HashMap<PathBuf, String>>;
    /// Current ordered item ids of a playlist.
    async fn playlist_items(&self, playlist_id: &str) -> anyhow::Result<Vec<String>>;
    /// Replace content and order of a playlist in one call.
    async fn replace_playlist(&self, playlist_id: &str, items: &[String]) -> anyhow::Result<()>;
}

/// Mirrors all enabled YouTube playlists to the target, writing only playlists that differ.
pub async fn sync<T: PlaylistTarget>(s: &MsState, t: &T, rewrite: Option<&MsJellyfinRewrite>) {
    let lists: Vec<(PlaylistConfig, String)> = DB
        .get_playlist_config()
        .into_iter()
        .filter(|c| c.enabled)
        .filter_map(|c| T::target_playlist(&c).map(str::to_owned).map(|id| (c, id)))
        .collect();
    if lists.is_empty() {
        debug!("{}: no playlists to sync", T::NAME);
        return;
    }

    let library = match t.library().await {
        Ok(library) => library,
        Err(err) => {
            error!("{}: failed to fetch library: {err}", T::NAME);
            return;
        }
    };

    // Compute everything up front so the file cache lock is not held across awaits.
    let desired: Vec<(PlaylistConfig, String, Vec<String>)> = {
        let mut cache = s.file_cache.lock().unwrap();
        musicfiles::rebuild_cache(s, &mut cache);
        lists
            .into_iter()
            .map(|(conf, target_id)| {
                let mut items = DB
                    .try_get_playlist(&conf.playlist_id)
                    .map(|p| p.items)
                    .unwrap_or_default();
                items.sort_by_key(|i| i.position);
                let ids = desired_ids(&items, &cache.lookup, &library, rewrite);
                (conf, target_id, ids)
            })
            .collect()
    };

    for (conf, target_id, desired) in desired {
        let current = match t.playlist_items(&target_id).await {
            Ok(current) => current,
            Err(err) => {
                error!("{}: failed to fetch playlist {target_id}: {err}", T::NAME);
                continue;
            }
        };

        if current == desired {
            debug!("{}: playlist {} unchanged", T::NAME, conf.playlist_id);
            continue;
        }
        // An empty library (scan running, wrong collection) must not wipe a playlist.
        if desired.is_empty() {
            warn!(
                "{}: no items of {} found on server, not clearing playlist {target_id}",
                T::NAME,
                conf.playlist_id
            );
            continue;
        }

        info!(
            "{}: updating playlist {target_id} from {} ({} -> {} items)",
            T::NAME,
            conf.playlist_id,
            current.len(),
            desired.len()
        );
        if let Err(err) = t.replace_playlist(&target_id, &desired).await {
            error!("{}: failed to update playlist {target_id}: {err}", T::NAME);
        }
    }
}

/// Maps ordered playlist items to server ids, skipping items not (yet) on disk or on the server.
fn desired_ids(
    items: &[PlaylistItem],
    local: &HashMap<YoutubeVideoId, PathBuf>,
    library: &HashMap<PathBuf, String>,
    rewrite: Option<&MsJellyfinRewrite>,
) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| {
            let path = local.get(&item.video_id)?;
            let server_path = rewrite_path(path, rewrite);
            let id = library.get(&server_path);
            if id.is_none() {
                debug!(
                    "{} not on server at {}",
                    item.video_id,
                    server_path.display()
                );
            }
            id.cloned()
        })
        .collect()
}

fn rewrite_path(path: &Path, rewrite: Option<&MsJellyfinRewrite>) -> PathBuf {
    rewrite
        .and_then(|r| {
            path.strip_prefix(&r.from)
                .ok()
                .map(|p| Path::new(&r.to).join(p))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod test {
    use super::*;

    fn item(id: &str, position: u32) -> PlaylistItem {
        PlaylistItem {
            video_id: YoutubeVideoId::new(id.to_string()),
            title: String::new(),
            artist: String::new(),
            position,
        }
    }

    #[test]
    fn test_desired_ids() {
        let items = [
            item("a", 0),
            item("missing_local", 1),
            item("b", 2),
            item("unscanned", 3),
        ];
        let local = HashMap::from([
            (
                YoutubeVideoId::new("a".to_string()),
                PathBuf::from("/music/x/a.mp3"),
            ),
            (
                YoutubeVideoId::new("b".to_string()),
                PathBuf::from("/music/b.mp3"),
            ),
            (
                YoutubeVideoId::new("unscanned".to_string()),
                PathBuf::from("/music/u.mp3"),
            ),
        ]);
        let library = HashMap::from([
            (PathBuf::from("/srv/x/a.mp3"), "ja".to_string()),
            (PathBuf::from("/srv/b.mp3"), "jb".to_string()),
        ]);
        let rewrite = MsJellyfinRewrite {
            from: "/music".into(),
            to: "/srv".into(),
        };

        assert_eq!(
            desired_ids(&items, &local, &library, Some(&rewrite)),
            ["ja", "jb"]
        );
        assert!(desired_ids(&items, &local, &library, None).is_empty());
    }
}

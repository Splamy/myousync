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
                let items = DB
                    .try_get_playlist(&conf.playlist_id)
                    .map(|p| p.items)
                    .unwrap_or_default();
                let ids = desired_ids(&items, &cache.lookup, &library, rewrite);
                (conf, target_id, ids)
            })
            .collect()
    };

    for (conf, target_id, desired) in desired {
        match sync_playlist(t, &target_id, &desired).await {
            Ok(Synced::Unchanged) => debug!("{}: playlist {} unchanged", T::NAME, conf.playlist_id),
            Ok(Synced::Updated) => info!(
                "{}: updated playlist {target_id} from {} ({} items)",
                T::NAME,
                conf.playlist_id,
                desired.len()
            ),
            Ok(Synced::SkippedEmpty) => warn!(
                "{}: no items of {} found on server, not clearing playlist {target_id}",
                T::NAME,
                conf.playlist_id
            ),
            Err(err) => error!("{}: failed to sync playlist {target_id}: {err}", T::NAME),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Synced {
    Unchanged,
    Updated,
    SkippedEmpty,
}

/// Diffs one server playlist against the desired ids and replaces it only if they differ.
async fn sync_playlist<T: PlaylistTarget>(
    t: &T,
    target_id: &str,
    desired: &[String],
) -> anyhow::Result<Synced> {
    let current = t.playlist_items(target_id).await?;
    if current == desired {
        return Ok(Synced::Unchanged);
    }
    // An empty library (scan running, wrong collection) must not wipe a playlist.
    if desired.is_empty() {
        return Ok(Synced::SkippedEmpty);
    }
    t.replace_playlist(target_id, desired).await?;
    Ok(Synced::Updated)
}

/// Maps ordered playlist items to server ids, skipping items not (yet) on disk or on the server.
fn desired_ids(
    items: &[PlaylistItem],
    local: &HashMap<YoutubeVideoId, PathBuf>,
    library: &HashMap<PathBuf, String>,
    rewrite: Option<&MsJellyfinRewrite>,
) -> Vec<String> {
    let mut items: Vec<&PlaylistItem> = items.iter().collect();
    items.sort_by_key(|i| i.position);
    items
        .into_iter()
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
    use std::sync::Mutex;

    use super::*;

    fn vid(id: &str) -> YoutubeVideoId {
        YoutubeVideoId::new(id.to_string())
    }

    fn item(id: &str, position: u32) -> PlaylistItem {
        PlaylistItem {
            video_id: vid(id),
            title: String::new(),
            artist: String::new(),
            position,
        }
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(ToString::to_string).collect()
    }

    /// In-memory server playlist that counts calls.
    #[derive(Default)]
    struct MockTarget {
        playlist: Mutex<Vec<String>>,
        fail_get: bool,
        gets: Mutex<usize>,
        replaces: Mutex<Vec<Vec<String>>>,
    }

    impl MockTarget {
        fn with(items: &[&str]) -> Self {
            Self {
                playlist: Mutex::new(ids(items)),
                ..Default::default()
            }
        }
    }

    impl PlaylistTarget for MockTarget {
        const NAME: &'static str = "Mock";

        fn target_playlist(conf: &PlaylistConfig) -> Option<&str> {
            conf.jelly_playlist_id.as_ref().map(AsRef::as_ref)
        }

        async fn library(&self) -> anyhow::Result<HashMap<PathBuf, String>> {
            Ok(HashMap::new())
        }

        async fn playlist_items(&self, playlist_id: &str) -> anyhow::Result<Vec<String>> {
            assert_eq!(playlist_id, "pl");
            *self.gets.lock().unwrap() += 1;
            anyhow::ensure!(!self.fail_get, "server down");
            Ok(self.playlist.lock().unwrap().clone())
        }

        async fn replace_playlist(
            &self,
            playlist_id: &str,
            items: &[String],
        ) -> anyhow::Result<()> {
            assert_eq!(playlist_id, "pl");
            self.replaces.lock().unwrap().push(items.to_vec());
            *self.playlist.lock().unwrap() = items.to_vec();
            Ok(())
        }
    }

    #[tokio::test]
    async fn unchanged_playlist_is_not_written() {
        let t = MockTarget::with(&["a", "b"]);
        let res = sync_playlist(&t, "pl", &ids(&["a", "b"])).await.unwrap();
        assert_eq!(res, Synced::Unchanged);
        assert!(t.replaces.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn add_remove_and_reorder_use_one_replace() {
        // "b" removed, "c" added, "a" moved to the end.
        let t = MockTarget::with(&["a", "b", "x"]);
        let desired = ids(&["x", "c", "a"]);
        let res = sync_playlist(&t, "pl", &desired).await.unwrap();
        assert_eq!(res, Synced::Updated);
        assert_eq!(*t.replaces.lock().unwrap(), [desired.clone()]);
        assert_eq!(*t.gets.lock().unwrap(), 1);

        // Second run sees the new state and does nothing.
        let res = sync_playlist(&t, "pl", &desired).await.unwrap();
        assert_eq!(res, Synced::Unchanged);
        assert_eq!(t.replaces.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn manual_additions_on_server_are_removed() {
        let t = MockTarget::with(&["a", "manual", "b"]);
        let res = sync_playlist(&t, "pl", &ids(&["a", "b"])).await.unwrap();
        assert_eq!(res, Synced::Updated);
        assert_eq!(*t.playlist.lock().unwrap(), ids(&["a", "b"]));
    }

    #[tokio::test]
    async fn empty_playlist_gets_filled() {
        let t = MockTarget::with(&[]);
        let res = sync_playlist(&t, "pl", &ids(&["a"])).await.unwrap();
        assert_eq!(res, Synced::Updated);
        assert_eq!(*t.playlist.lock().unwrap(), ids(&["a"]));
    }

    #[tokio::test]
    async fn empty_desired_never_clears_server_playlist() {
        let t = MockTarget::with(&["a", "b"]);
        let res = sync_playlist(&t, "pl", &[]).await.unwrap();
        assert_eq!(res, Synced::SkippedEmpty);
        assert!(t.replaces.lock().unwrap().is_empty());
        assert_eq!(*t.playlist.lock().unwrap(), ids(&["a", "b"]));
    }

    #[tokio::test]
    async fn failed_fetch_does_not_write() {
        let t = MockTarget {
            fail_get: true,
            ..MockTarget::with(&["a"])
        };
        assert!(sync_playlist(&t, "pl", &ids(&["b"])).await.is_err());
        assert!(t.replaces.lock().unwrap().is_empty());
    }

    #[test]
    fn desired_ids_orders_by_position_and_skips_missing() {
        // Deliberately out of order; position decides.
        let items = [
            item("b", 2),
            item("unscanned", 3),
            item("a", 0),
            item("missing_local", 1),
        ];
        let local = HashMap::from([
            (vid("a"), PathBuf::from("/music/x/a.mp3")),
            (vid("b"), PathBuf::from("/music/b.mp3")),
            (vid("unscanned"), PathBuf::from("/music/u.mp3")),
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
        // Without the rewrite the server paths don't match anything.
        assert!(desired_ids(&items, &local, &library, None).is_empty());
    }

    #[test]
    fn rewrite_only_applies_to_matching_prefix() {
        let rewrite = MsJellyfinRewrite {
            from: "/music".into(),
            to: "/srv".into(),
        };
        assert_eq!(
            rewrite_path(Path::new("/music/a/b.mp3"), Some(&rewrite)),
            Path::new("/srv/a/b.mp3")
        );
        assert_eq!(
            rewrite_path(Path::new("/other/b.mp3"), Some(&rewrite)),
            Path::new("/other/b.mp3")
        );
        // Prefix match is per path component, not per string.
        assert_eq!(
            rewrite_path(Path::new("/musicx/b.mp3"), Some(&rewrite)),
            Path::new("/musicx/b.mp3")
        );
    }
}

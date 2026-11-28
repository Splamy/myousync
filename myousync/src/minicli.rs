use crate::{
    auth,
    dbdata::{DB, PlaylistConfig},
};

xflags::xflags! {
    cmd myousync {
        /// Start the server, config from MYOUSYNC_CONFIG_FILE or ./myousync.toml
        default cmd serve {}
        /// Start the server with the given config file
        cmd run { required config: String }
        /// Add a user or update its password. Reads the password from stdin
        cmd user-add { required name: String }
        /// Remove a user
        cmd user-remove { required name: String }
        /// List all users
        cmd user-list {}
        /// Add a playlist, optionally mirrored to a Jellyfin playlist
        cmd lists-add { required list_id: String optional jellyfin_id: String }
        /// Remove a playlist
        cmd lists-remove { required list_id: String }
        /// List all playlists
        cmd lists-list {}
    }
}

pub fn process_args() -> CliResult {
    match Myousync::from_env_or_exit().subcommand {
        MyousyncCmd::Serve(_) => return CliResult::Continue(None),
        MyousyncCmd::Run(Run { config }) => return CliResult::Continue(Some(config)),
        MyousyncCmd::UserAdd(UserAdd { name }) => {
            let mut password = String::new();
            if let Err(err) = std::io::stdin().read_line(&mut password) {
                println!("Failed to read password from stdin: {err}");
                return CliResult::Exit;
            }
            let password = password.trim_end_matches(['\r', '\n']);
            if password.is_empty() {
                println!("Password must not be empty");
                return CliResult::Exit;
            }

            DB.add_user(&name, &auth::hash_password(password));
            println!("Password set for user {name}");
        }
        MyousyncCmd::UserRemove(UserRemove { name }) => {
            if DB.delete_user(&name) == 0 {
                println!("Did not find any matching user for {name}");
            } else {
                println!("Successfully deleted user {name}");
            }
        }
        MyousyncCmd::UserList(_) => {
            for user in DB.get_users() {
                println!("{}", user.username);
            }
        }
        MyousyncCmd::ListsAdd(ListsAdd {
            list_id,
            jellyfin_id,
        }) => {
            let mut list_conf = PlaylistConfig::new(list_id.into());
            list_conf.jelly_playlist_id = jellyfin_id.map(Into::into);
            DB.add_playlist_config(&list_conf);
        }
        MyousyncCmd::ListsRemove(ListsRemove { list_id }) => {
            DB.delete_playlist_config(&list_id.into());
        }
        MyousyncCmd::ListsList(_) => {
            for list in DB.get_playlist_config() {
                println!(
                    "{} [{}] Jelly:{}",
                    list.playlist_id,
                    if list.enabled { "✅️" } else { "❌️" },
                    list.jelly_playlist_id.as_ref().map_or("❌️", |j| j.as_ref())
                );
            }
        }
    }

    CliResult::Exit
}

pub enum CliResult {
    Exit,
    Continue(Option<String>), // Config path
}

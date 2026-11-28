<script lang="ts">
	import { onMount } from "svelte";
	import { get } from "svelte/store";
	import { Button, Card, Dialog, Switch, TextField, Toggle } from "svelte-ux";
	import { mdiContentSave, mdiPlus, mdiTrashCan } from "@mdi/js";
	import { API_URL, type PlaylistConfig } from "./defs";
	import { AUTH } from "./auth";

	interface Row {
		/** Id stored on the server; empty for the new-playlist row. */
		original_id: string;
		saved: PlaylistConfig;
		edit: PlaylistConfig;
		error?: string;
	}

	const empty = (): PlaylistConfig => ({
		playlist_id: "",
		jelly_playlist_id: "",
		enabled: true,
	});

	let rows: Row[] = $state([]);
	let newRow: Row = $state(toRow(empty(), ""));
	let loadError = $state("");

	function toRow(conf: PlaylistConfig, original_id = conf.playlist_id): Row {
		const norm = { ...conf, jelly_playlist_id: conf.jelly_playlist_id ?? "" };
		return { original_id, saved: norm, edit: { ...norm } };
	}

	function isDirty(row: Row) {
		return (
			row.edit.playlist_id !== row.saved.playlist_id ||
			row.edit.jelly_playlist_id !== row.saved.jelly_playlist_id ||
			row.edit.enabled !== row.saved.enabled
		);
	}

	async function api(path: string, method: string, body?: unknown) {
		const res = await fetch(`${API_URL}${path}`, {
			method,
			mode: "cors",
			headers: {
				"Content-Type": "application/json",
				Authorization: `Bearer ${get(AUTH.jwt)}`,
			},
			body: body === undefined ? undefined : JSON.stringify(body),
		});
		if (!res.ok) {
			throw new Error((await res.text()) || res.statusText);
		}
		return res;
	}

	async function load() {
		try {
			const res = await api("/playlists", "GET");
			const list: PlaylistConfig[] = await res.json();
			rows = list
				.sort((a, b) => a.playlist_id.localeCompare(b.playlist_id))
				.map((c) => toRow(c));
			loadError = "";
		} catch (e) {
			loadError = `Failed to load playlists: ${e}`;
		}
	}

	async function save(row: Row) {
		const id = row.original_id || row.edit.playlist_id.trim();
		if (!id) {
			row.error = "YouTube playlist id is required";
			return;
		}
		// Prevent silently overwriting another playlist when changing the id.
		const target = row.edit.playlist_id.trim();
		if (target !== row.original_id && rows.some((r) => r.original_id === target)) {
			row.error = `Playlist ${target} already exists`;
			return;
		}
		try {
			await api(`/playlists/${encodeURIComponent(id)}`, "POST", {
				...row.edit,
				jelly_playlist_id: row.edit.jelly_playlist_id || null,
			});
			row.error = undefined;
			if (row === newRow) newRow = toRow(empty(), "");
			await load();
		} catch (e) {
			row.error = `${e}`;
		}
	}

	async function remove(row: Row) {
		try {
			await api(`/playlists/${encodeURIComponent(row.original_id)}/delete`, "POST");
			await load();
		} catch (e) {
			row.error = `${e}`;
		}
	}

	onMount(load);
</script>

{#snippet fields(row: Row)}
	<TextField
		bind:value={row.edit.playlist_id}
		label="YouTube playlist id"
		labelPlacement="float"
		class="grow"
	/>
	<TextField
		bind:value={row.edit.jelly_playlist_id}
		label="Jellyfin playlist id (optional)"
		labelPlacement="float"
		class="grow"
	/>
	<label class="flex gap-2 items-center text-sm">
		Enabled
		<Switch bind:checked={row.edit.enabled} color="success" />
	</label>
{/snippet}

<div class="p-4 flex gap-4 flex-col">
	{#if loadError}
		<div class="text-danger">{loadError}</div>
	{/if}

	{#each rows as row (row.original_id)}
		<Card class="p-4">
			<div class="flex gap-4 items-center flex-wrap">
				{@render fields(row)}
				<Button
					on:click={() => save(row)}
					icon={mdiContentSave}
					variant="fill"
					color="primary"
					disabled={!isDirty(row)}>Save</Button
				>
				<Toggle let:on={open} let:toggle let:toggleOff>
					<Button on:click={toggle} icon={mdiTrashCan} variant="outline" color="danger"
						>Remove</Button
					>
					<Dialog {open} on:close={toggleOff}>
						<div slot="title">Remove playlist {row.original_id}?</div>
						<div class="px-6 py-3">
							It will no longer be synced. Downloaded songs are kept.
						</div>
						<div slot="actions">
							<Button on:click={() => remove(row)} variant="fill" color="danger"
								>Remove</Button
							>
							<Button>Cancel</Button>
						</div>
					</Dialog>
				</Toggle>
			</div>
			{#if row.error}
				<div class="text-danger text-sm pt-2">{row.error}</div>
			{/if}
		</Card>
	{:else}
		{#if !loadError}
			<div class="text-surface-content/50">No playlists yet.</div>
		{/if}
	{/each}

	<Card class="p-4" title="Add playlist">
		<div class="flex gap-4 items-center flex-wrap">
			{@render fields(newRow)}
			<Button
				on:click={() => save(newRow)}
				icon={mdiPlus}
				variant="fill"
				color="primary"
				disabled={!newRow.edit.playlist_id.trim()}>Add</Button
			>
		</div>
		{#if newRow.error}
			<div class="text-danger text-sm pt-2">{newRow.error}</div>
		{/if}
	</Card>
</div>

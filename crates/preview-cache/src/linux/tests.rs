use super::*;
use std::{
    os::unix::fs::symlink,
    sync::{Arc, Barrier},
    thread,
};

fn epoch() -> NonZeroU64 {
    NonZeroU64::new(1).unwrap()
}

fn parent() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), Permissions::from_mode(0o700)).unwrap();
    root
}

fn data(label: &[u8]) -> Assets {
    Assets::new(
        label.to_vec(),
        b"same fixed script".to_vec(),
        b"same fixed style".to_vec(),
    )
    .unwrap()
}

fn recipe(assets: &Assets) -> FixtureRecipe {
    FixtureRecipe {
        approved_fixture_source_sha256: Digest::of(b"approved synthetic fixture"),
        recipe_sha256: Digest::of(b"emit-only-v1"),
        producer_sha256: Digest::of(b"synthetic staged producer"),
        toolchain_sha256: Digest::of(b"rustc/sysroot immutable closure"),
        platform_sha256: Digest::of(b"linux-x86_64"),
        environment_sha256: Digest::of(b"empty HOME; C.UTF-8"),
        expected: assets.pins(),
    }
}

fn local() -> (tempfile::TempDir, OwnerCache, Assets, PreparedFixture) {
    let root = parent();
    let cache = OwnerCache::create(root.path(), epoch()).unwrap();
    let assets = data(b"<button>Save</button>");
    let prepared = cache.prepare(recipe(&assets)).unwrap();
    (root, cache, assets, prepared)
}

fn member(cache: &OwnerCache, prepared: &PreparedFixture, name: &str) -> std::path::PathBuf {
    cache.path().join(prepared.key().to_string()).join(name)
}

#[test]
fn exact_cold_then_warm_hit_yields_only_three_verified_routes() {
    let (_root, cache, assets, prepared) = local();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Absent));
    assert_eq!(cache.store(&prepared, &assets), Ok(Store::Published));
    assert_eq!(cache.store(&prepared, &assets), Ok(Store::VerifiedExisting));
    let Lookup::Hit(warm) = cache.lookup(&prepared) else {
        panic!("expected warm verified hit");
    };
    assert_eq!(warm, assets);
    for (kind, name) in AssetKind::ALL.into_iter().zip(["/", "/app.js", "/app.css"]) {
        assert_eq!(kind.route(), name);
        assert_eq!(Digest::of(warm.get(kind)), prepared.pins.get(kind));
    }
}

#[test]
fn every_recipe_stamp_or_asset_digest_change_is_cold() {
    let (_root, cache, assets, prepared) = local();
    let recipe = recipe(&assets);
    let different = Digest::of(b"changed stamp");
    assert_eq!(cache.store(&prepared, &assets), Ok(Store::Published));
    for mutation in 0..9 {
        let mut changed = recipe.clone();
        match mutation {
            0 => changed.approved_fixture_source_sha256 = different,
            1 => changed.recipe_sha256 = different,
            2 => changed.producer_sha256 = different,
            3 => changed.toolchain_sha256 = different,
            4 => changed.platform_sha256 = different,
            5 => changed.environment_sha256 = different,
            6 => changed.expected.index = different,
            7 => changed.expected.script = different,
            _ => changed.expected.style = different,
        }
        let changed = cache.prepare(changed).unwrap();
        assert_ne!(prepared.key(), changed.key());
        assert_eq!(cache.lookup(&changed), Lookup::Miss(Miss::Absent));
    }
    assert_eq!(
        cache.store(&prepared, &data(b"<button>Stop</button>")),
        Err(Error::OutputMismatch),
    );
    assert_eq!(cache.lookup(&prepared), Lookup::Hit(assets));
}

#[test]
fn independently_pinned_bytes_defeat_a_self_consistent_tamper() {
    let (_root, cache, assets, prepared) = local();
    cache.store(&prepared, &assets).unwrap();
    let altered = data(b"<button>Fake</button>");
    let index = member(&cache, &prepared, "index");
    fs::set_permissions(&index, Permissions::from_mode(0o600)).unwrap();
    fs::write(&index, altered.get(AssetKind::Index)).unwrap();
    fs::set_permissions(&index, Permissions::from_mode(0o400)).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));

    // Alter the manifest as well. Digest self-consistency alone is not admission.
    let manifest = member(&cache, &prepared, MANIFEST_NAME);
    let mut replacement: Manifest = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    replacement.pins = altered.pins();
    fs::set_permissions(&manifest, Permissions::from_mode(0o600)).unwrap();
    fs::write(&manifest, serde_json::to_vec(&replacement).unwrap()).unwrap();
    fs::set_permissions(&manifest, Permissions::from_mode(0o400)).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));
    assert_eq!(cache.store(&prepared, &assets), Ok(Store::Corrupt));
    assert_eq!(fs::read(index).unwrap(), altered.get(AssetKind::Index));
}

#[test]
fn missing_symlink_and_malformed_hit_fail_closed() {
    let (root, cache, assets, prepared) = local();
    cache.store(&prepared, &assets).unwrap();
    let script = member(&cache, &prepared, "script");
    fs::remove_file(&script).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));

    let other = root.path().join("not-a-cache-asset");
    fs::write(&other, assets.get(AssetKind::Script)).unwrap();
    fs::set_permissions(&other, Permissions::from_mode(0o400)).unwrap();
    symlink(&other, &script).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));
    fs::remove_file(&script).unwrap();
    fs::hard_link(&other, &script).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));
    fs::remove_file(&script).unwrap();

    let manifest = member(&cache, &prepared, MANIFEST_NAME);
    fs::set_permissions(&manifest, Permissions::from_mode(0o600)).unwrap();
    fs::write(&manifest, b"{\"schema\":1,\"schema\":1}").unwrap();
    fs::set_permissions(&manifest, Permissions::from_mode(0o400)).unwrap();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Corrupt));
    assert_eq!(fs::read(other).unwrap(), assets.get(AssetKind::Script));
}

#[test]
fn stale_transferred_and_revoked_authority_never_reads_or_republishes() {
    let (root, cache, assets, prepared) = local();
    cache.store(&prepared, &assets).unwrap();
    let same_labels_other_owner = OwnerCache::create(root.path(), epoch()).unwrap();
    assert_eq!(
        same_labels_other_owner.lookup(&prepared),
        Lookup::Miss(Miss::BindingMismatch)
    );
    assert_eq!(
        same_labels_other_owner.store(&prepared, &assets),
        Err(Error::BindingMismatch)
    );
    let _ = cache
        .state
        .lock()
        .unwrap()
        .entries
        .get_mut(&prepared.key())
        .map(|entry| {
            entry.since = Instant::now() - MAX_TTL;
        });
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Expired));
    assert_eq!(cache.store(&prepared, &assets), Ok(Store::Expired));

    cache.revoke();
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::ScopeRevoked));
    assert_eq!(cache.store(&prepared, &assets), Err(Error::ScopeRevoked));
    assert_eq!(
        cache.prepare(recipe(&assets)).err(),
        Some(Error::ScopeRevoked)
    );
}

#[test]
fn capacity_limits_and_partial_writes_never_show_new_hit() {
    let root = parent();
    let limits = Limits {
        entries: 1,
        ..Limits::default()
    };
    let cache = OwnerCache::with_limits(root.path(), epoch(), limits).unwrap();
    let assets = data(b"<button>First</button>");
    let first = cache.prepare(recipe(&assets)).unwrap();
    let stage = tempfile::Builder::new()
        .prefix(".stage-")
        .tempdir_in(cache.path())
        .unwrap();
    fs::write(stage.path().join("index"), b"interrupted, not published").unwrap();
    assert_eq!(cache.lookup(&first), Lookup::Miss(Miss::Absent));
    assert_eq!(cache.store(&first, &assets), Ok(Store::Published));

    let other = data(b"<button>Second</button>");
    let second = cache.prepare(recipe(&other)).unwrap();
    assert_eq!(cache.store(&second, &other), Ok(Store::AtCapacity));
    assert_eq!(cache.lookup(&second), Lookup::Miss(Miss::Absent));
    assert_eq!(cache.lookup(&first), Lookup::Hit(assets.clone()));

    let tiny = OwnerCache::with_limits(
        root.path(),
        epoch(),
        Limits {
            bytes: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    let beginning = tiny.prepare(recipe(&assets)).unwrap();
    assert_eq!(tiny.store(&beginning, &assets), Ok(Store::AtCapacity));
    assert_eq!(Assets::new(Vec::new(), vec![1], vec![2]), Err(Error::Limit));
    assert_eq!(
        Assets::new(vec![1; MAX_ASSET_BYTES], vec![2; MAX_ASSET_BYTES], vec![3]),
        Err(Error::Limit)
    );
}

#[test]
fn concurrent_stores_publish_once_and_never_replace_existing_directory() {
    let (_root, cache, assets, _) = local();
    let cache = Arc::new(cache);
    let assets = Arc::new(assets);
    let start = Arc::new(Barrier::new(3));
    let mut joins = vec![];
    for _ in 0..2 {
        let (cache, assets, start) = (cache.clone(), assets.clone(), start.clone());
        joins.push(thread::spawn(move || {
            let prepared = cache.prepare(recipe(&assets)).unwrap();
            start.wait();
            cache.store(&prepared, &assets).unwrap()
        }));
    }
    start.wait();
    let values: Vec<_> = joins.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(values.iter().filter(|r| **r == Store::Published).count(), 1);
    assert_eq!(
        values
            .iter()
            .filter(|r| **r == Store::VerifiedExisting)
            .count(),
        1
    );

    let other = data(b"<button>Second</button>");
    let prepared = cache.prepare(recipe(&other)).unwrap();
    let target = cache.path().join(prepared.key().to_string());
    fs::create_dir(&target).unwrap();
    fs::write(target.join("existing"), b"do not replace").unwrap();
    assert_eq!(cache.store(&prepared, &other), Err(Error::Io));
    assert_eq!(cache.lookup(&prepared), Lookup::Miss(Miss::Absent));
    assert_eq!(
        fs::read(target.join("existing")).unwrap(),
        b"do not replace"
    );
}

#[test]
fn unsafe_parent_directory_is_not_touched() {
    let root = parent();
    let publicly_visible = root.path().join("public");
    fs::create_dir(&publicly_visible).unwrap();
    fs::set_permissions(&publicly_visible, Permissions::from_mode(0o755)).unwrap();
    let alias = root.path().join("alias");
    symlink(&publicly_visible, &alias).unwrap();
    for dir in [&publicly_visible, &alias] {
        assert_eq!(
            OwnerCache::create(dir, epoch()).err(),
            Some(Error::InvalidOwnerDirectory)
        );
    }
    assert!(fs::read_dir(&publicly_visible).unwrap().next().is_none());
}

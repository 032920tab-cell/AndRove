//! Optional local data provider for the owning client VM. It must be a fast
//! in-memory lookup: never block the simulation, log prompts, request a
//! permission, or send data to a remote service from this callback.
use crate::runtime_owner::Runtime;
use mlua::Lua;
use serde_json::Value;

pub struct Query<'a> {
    pub topic: &'a str,
    pub key: Option<&'a str>,
    pub subkey: Option<&'a str>,
}
pub trait Provider: 'static {
    /// Return only a record the active client may see. Keys are untrusted
    /// input, not requests to open a path, fetch a URL or identify an account.
    fn lookup(&self, query: Query<'_>) -> Option<Value>;
}
struct Installed(Box<dyn Provider>);

pub(super) fn lookup(
    lua: &Lua,
    topic: &str,
    key: Option<&str>,
    subkey: Option<&str>,
) -> Option<Value> {
    let host = lua.app_data_ref::<Installed>()?;
    // Only data topics. Consent, plugin access, virtual input, network
    // switches and capture permissions cannot come from a data lookup.
    match topic {
        "campaign"
        | "animations"
        | "packages"
        | "assetVersions"
        | "latestVersionUri"
        | "modelAssets"
        | "modelVersions"
        | "meshParts"
        | "speech"
        | "video"
        | "favorites"
        | "inventory"
        | "outfits"
        | "headShapes"
        | "badges"
        | "playable"
        | "startPlaces"
        | "canPromptOptIn"
        | "region"
        | "transferEligibility"
        | "passOwnership"
        | "robloxSubscription"
        | "subscriptionProduct"
        | "subscription"
        | "subscriptionPayments"
        | "productScore"
        | "topProducts"
        | "friendsInUniverse"
        | "friendsOnline"
        | "friendsWhoPlayed"
        | "joinData"
        | "deviceCamera"
        | "profile"
        | "callInvites"
        | "rsvp"
        | "experienceEvent"
        | "upcomingEvents"
        | "canChat"
        | "chatPair"
        | "directChat"
        | "textGenerations" => {}
        _ => return None,
    }
    host.0.lookup(Query { topic, key, subkey })
}

impl Runtime {
    /// Register a per-session provider, or disconnect it with None. Explicit
    /// snapshot values (including false and null) always take precedence.
    /// The provider is not shared with worker Actors. Use patch_client_data
    /// for data that must propagate to Actors on the next world sync.
    pub fn set_client_data_provider(
        &mut self,
        provider: Option<Box<dyn Provider>>,
    ) -> Result<(), String> {
        self.with_host_world(|lua, world| {
            match provider {
                Some(p) => {
                    lua.set_app_data(Installed(p));
                }
                None => {
                    lua.remove_app_data::<Installed>();
                }
            }
            let mut w = world.borrow_mut();
            w.note_snapshot_write();
            w.snapshot.invalidate_media();
            Ok(())
        })?
        .ok_or_else(|| "Client closed".to_owned())
    }

    /// Owner-thread update without a replication delta. Replace whole topics
    /// atomically; null removes a topic and allows provider fallback again.
    /// This is a trusted host operation, never a script command.
    pub fn patch_client_data(&mut self, patch: Value) -> Result<(), String> {
        let Value::Object(patch) = patch else {
            return Err("Expected client data object".into());
        };
        if patch.len() > 128
            || patch.keys().any(|k| {
                k.is_empty() || k.len() > 64 || !k.bytes().all(|c| c.is_ascii_alphanumeric())
            })
        {
            return Err("Invalid client data topic".into());
        }
        self.with_host_world(|_, world| {
            let mut w = world.borrow_mut();
            if patch.is_empty() {
                return Ok(());
            }
            if w.snapshot
                .get("client_api")
                .is_some_and(|v| !v.is_object() && !v.is_null())
            {
                return Err("Invalid client data snapshot".into());
            }
            w.note_snapshot_write();
            w.snapshot.patch_client_data(patch);
            Ok(())
        })?
        .ok_or_else(|| "Client closed".to_owned())
    }
}

//! Sparse observers; each refresh builds at most one graph per observed world.
use super::*;
use crate::rust_host::signals;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};
// Each refresh snapshots the watches before dispatch. Share instance IDs
// and use static derived names so that snapshotting doesn't copy strings.
type Key = (usize, Rc<str>, &'static str);
struct Watch {
    world: Weak<RefCell<world::World>>,
    last: Option<Observation>,
}
#[derive(Clone, PartialEq)]
enum Observation {
    Root(Option<Rc<str>>),
    Active(bool),
    Hinges(usize),
}

fn observe(
    ctx: &WorldRef,
    graph: &Graph,
    key: &Key,
    roots: &mut HashMap<&str, Option<Observation>>,
) -> mlua::Result<Observation> {
    let id = key.1.as_ref();
    match key.2 {
        "Active" => return graph.active(id).map(Observation::Active),
        "AreHingesDetected" => return graph.vehicle_hinges(id, &mut 0).map(Observation::Hinges),
        _ => {}
    }
    if let Some(Some(value)) = roots.get(id) {
        return Ok(value.clone());
    }
    #[cfg(test)]
    ROOT_READS.with(|n| n.set(n.get() + 1));
    if roots.len() < 2 {
        return Ok(Observation::Root(graph.root(ctx, id)?.map(Rc::from)));
    }
    if container(ctx, id, false)?.is_none() {
        return Ok(Observation::Root(None));
    }
    let members = graph.connected(id, true)?;
    let root = geometry::mass_assembly_root(ctx, &members, id)?;
    let value = Observation::Root(Some(Rc::from(root)));
    for member in members {
        if let Some(slot) = roots.get_mut(member.as_str()) {
            *slot = Some(value.clone());
        }
    }
    Ok(value)
}
#[derive(Default)]
struct Watches {
    entries: HashMap<Key, Watch>,
    refreshing: bool,
}
#[derive(Clone, Default)]
struct Registry(Rc<RefCell<Watches>>);
const LIMIT: usize = 4096;
#[cfg(test)]
thread_local! {
    static ROOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
fn registry(lua: &Lua) -> Registry {
    if let Some(r) = lua.app_data_ref::<Registry>() {
        return r.clone();
    }
    let r = Registry::default();
    lua.set_app_data(r.clone());
    r
}
fn interested(lua: &Lua, ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<bool> {
    Ok(signals::has_listeners(lua, ctx, id, "Changed")?
        || signals::has_listeners(lua, ctx, id, &format!("property:{key}"))?)
}
pub(crate) fn watch_signal(lua: &Lua, ctx: &WorldRef, id: &str, signal: &str) -> mlua::Result<()> {
    let key = if signal == "Changed" {
        if is_joint(ctx, id) {
            "Active"
        } else if world::is_a(ctx, id, "BasePart") {
            "AssemblyRootPart"
        } else {
            return Ok(());
        }
    } else if let Some(key) = signal
        .strip_prefix("property:")
        .filter(|key| derived_property(ctx, id, key))
    {
        key
    } else {
        return Ok(());
    };
    refresh(lua)?;
    let r = registry(lua);
    // Register both before the listener is attached. A second refresh
    // here would prune the first watch as not yet having any listeners.
    if signal == "Changed" && ctx.borrow().nodes.class_name(id) == Some("VehicleSeat") {
        watch_property(lua, ctx, id, "AreHingesDetected", &r)?;
    }
    watch_property(lua, ctx, id, key, &r)
}
fn watch_property(lua: &Lua, ctx: &WorldRef, id: &str, key: &str, r: &Registry) -> mlua::Result<()> {
    let key = match key {
        "Active" => "Active",
        "AssemblyRootPart" => "AssemblyRootPart",
        "AreHingesDetected" => "AreHingesDetected",
        _ => return Ok(()),
    };
    let token: Key = (Rc::as_ptr(ctx) as usize, Rc::from(id), key);
    if !r.0.borrow().entries.contains_key(&token) || !interested(lua, ctx, id, key)? {
        if r.0.borrow().entries.len() >= LIMIT && !r.0.borrow().entries.contains_key(&token) {
            return Err(err("joint observed-property limit exceeded"));
        }
        let last = Graph::build(
            ctx,
            if key != "AssemblyRootPart" {
                Scope::All
            } else {
                Scope::Rigid
            },
        )
        .and_then(|g| observe(ctx, &g, &token, &mut HashMap::new()))
        .ok();
        r.0.borrow_mut().entries.insert(
            token,
            Watch {
                world: Rc::downgrade(ctx),
                last,
            },
        );
    }
    Ok(())
}
pub(crate) fn refresh(lua: &Lua) -> mlua::Result<()> {
    let Some(r) = lua.app_data_ref::<Registry>().map(|r| r.clone()) else {
        return Ok(());
    };
    let entries = {
        let mut state = r.0.borrow_mut();
        if state.refreshing || state.entries.is_empty() {
            return Ok(());
        }
        state.refreshing = true;
        state
            .entries
            .iter()
            .map(|(k, w)| (k.clone(), w.world.clone()))
            .collect::<Vec<_>>()
    };
    let result = (|| {
        let mut worlds: HashMap<usize, (WorldRef, Vec<Key>)> = HashMap::new();
        for (key, weak) in entries {
            let Some(ctx) = weak.upgrade() else {
                r.0.borrow_mut().entries.remove(&key);
                continue;
            };
            if !ctx.borrow().nodes.is_live(&key.1)
                || !interested(lua, &ctx, &key.1, key.2)?
            {
                r.0.borrow_mut().entries.remove(&key);
                continue;
            }
            worlds
                .entry(key.0)
                .or_insert_with(|| (ctx, Vec::new()))
                .1
                .push(key);
        }
        let mut changes = Vec::new();
        for (_, (ctx, keys)) in worlds {
            let scope = if keys.iter().any(|k| k.2 != "AssemblyRootPart") {
                Scope::All
            } else {
                Scope::Rigid
            };
            let graph = Graph::build(&ctx, scope);
            // Membership and ranking are stable until callbacks run. Cache
            // only watched members, never a copy of the entire scene.
            let mut roots = HashMap::<&str, Option<Observation>>::new();
            if keys.len() > 1 {
                roots.extend(keys.iter().filter(|k| k.2 == "AssemblyRootPart")
                    .map(|k| (k.1.as_ref(), None)));
            }
            for key in &keys {
                let next = graph.as_ref().ok().and_then(|g| observe(&ctx, g, key, &mut roots).ok());
                let mut state = r.0.borrow_mut();
                let watch = state.entries.get_mut(key).unwrap();
                if watch.last != next {
                    changes.push((ctx.clone(), key.1.clone(), key.2));
                }
                watch.last = next;
            }
        }
        for (ctx, id, key) in changes {
            signals::fire(
                lua,
                &ctx,
                &id,
                "Changed",
                MultiValue::from_vec(vec![Value::String(lua.create_string(key)?)]),
            )?;
            signals::fire(
                lua,
                &ctx,
                &id,
                &format!("property:{key}"),
                MultiValue::new(),
            )?;
        }
        Ok(())
    })();
    r.0.borrow_mut().refreshing = false;
    result
}

#[test]
fn observer_refresh_resolves_each_rigid_group_once() {
    let lua = Lua::new();
    let ctx = Rc::new(RefCell::new(world::World::from_snapshot(&json!({
        "version":1,"sequence":0,"services":{"Workspace":"ws"},
        "nodes":[{"id":"game","class_name":"DataModel","name":"game"},
            {"id":"ws","class_name":"Workspace","name":"Workspace","parent":"game"}]
    }), None).unwrap()));
    let queue = Rc::new(RefCell::new(crate::rust_host::scheduler::Scheduler::new()));
    crate::rust_host::scheduler::install(&lua, &queue).unwrap();
    crate::rust_host::install_bindings(&lua, &ctx).unwrap();
    lua.load(r#"
        parts={}; links={}; seen={}
        for i=1,12 do
            local p=Instance.new("Part",workspace)
            parts[i]=p
            if i>1 then
                local w=Instance.new("WeldConstraint",workspace)
                w.Part0=parts[i-1]; w.Part1=p
                links[i]=w
            end
        end
        for i,p in parts do
            p:GetPropertyChangedSignal("AssemblyRootPart"):Connect(function()
                seen[i]=p.AssemblyRootPart
            end)
        end
    "#).exec().unwrap();
    let check = |expected| {
        ROOT_READS.with(|n| n.set(0));
        refresh(&lua).unwrap();
        assert_eq!(ROOT_READS.with(|n| n.get()), expected);
    };
    check(1);
    lua.load("links[7].Enabled=false").exec().unwrap();
    check(2);
    lua.load("parts[12].RootPriority=100").exec().unwrap();
    check(2);
    crate::rust_host::scheduler::step(&lua, &queue, std::time::Instant::now(), std::time::Duration::from_secs(1));
    lua.load("for i=7,12 do assert(seen[i]==parts[12]) end; assert(seen[1]==nil)").exec().unwrap();
    lua.load("links[7].Enabled=true").exec().unwrap();
    check(1);
}

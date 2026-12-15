//! Single bounded voxel blocks. Keep the operation off the Instance tree and
//! never retain the caller's mutable channel selection across a scheduler turn.
use super::*;
use crate::rust_host::signals;
use mlua::{AnyUserData, MetaMethod};

const READ: u8 = 0;
const WRITE: u8 = 1;
const MODIFY: u8 = 2;
const ITERATE: u8 = 3;
const CLASSES: [&str; 4] = [
    "TerrainReadOperation",
    "TerrainWriteOperation",
    "TerrainModifyOperation",
    "TerrainIterateOperation",
];

struct Operation<const MODE: u8> {
    world: Weak<RefCell<world::World>>,
    terrain: String,
    region: Region,
    channels: Vec<Channel>,
    committed: bool,
}

impl<const MODE: u8> Operation<MODE> {
    fn context(&self) -> Result<WorldRef> {
        if self.committed {
            return Err(err("Terrain block already committed"));
        }
        let ctx = self
            .world
            .upgrade()
            .ok_or_else(|| err("Terrain world was released"))?;
        ensure_terrain_receiver(&ctx, &self.terrain)?;
        Ok(ctx)
    }
}

impl<const MODE: u8> UserData for Operation<MODE> {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Object");
        fields.add_field_method_get("ClassName", |_, _| Ok(CLASSES[MODE as usize]));
        if MODE != WRITE {
            fields.add_field_function_get("Ready", |_, ud: AnyUserData| ud.user_value::<Value>());
        }
    }
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok(CLASSES[MODE as usize]));
        methods.add_method("IsA", |_, _, name: String| {
            Ok(name == "Object" || name == CLASSES[MODE as usize])
        });
        if MODE == WRITE {
            methods.add_method("GetBlock", |lua, this, ()| {
                let ctx = this.context()?;
                read_block(lua, &ctx, &this.terrain, &this.region, &this.channels)
            });
        }
        if MODE != READ {
            methods.add_method_mut("CommitBlock", |lua, this, block: Table| {
                let ctx = this.context()?;
                write_block(
                    &ctx,
                    &this.terrain,
                    &this.region,
                    &block,
                    Some(&this.channels),
                )?;
                this.committed = true;
                signals::deferred_once(lua, &ctx, MultiValue::new(), |_, args| Ok(args))
            });
        }
    }
}

fn start<const MODE: u8>(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    args: MultiValue,
    method: &str,
) -> Result<MultiValue> {
    let region = Region::parse(ctx, id, &args, method)?;
    let channels = requested_channels(&args[2])?;
    if channels.is_empty() {
        return Err(err("Expected at least one voxel channel"));
    }
    let op = Operation::<MODE> {
        world: Rc::downgrade(ctx),
        terrain: id.to_owned(),
        region,
        channels,
        committed: false,
    };
    let ready = if MODE != WRITE {
        // Keep call-time contents without pinning a forest of Luau tables
        // per pending operation. Charge the packed data to the VM heap.
        let size = op.region.size;
        let channels = op.channels.clone();
        let packed = lua.create_buffer_with_capacity(7 * op.region.len())?;
        with_grid(ctx, id, |grid| {
            let w = ctx.borrow();
            let source = snapshot::Snapshot::read(&w, id);
            let mut offset = 0;
            for x in 0..size[0] {
                for y in 0..size[1] {
                    for z in 0..size[2] {
                        let cell = Cell::from_voxel(
                            snapshot::lookup(grid, source.as_ref(), op.region.at(x, y, z)).as_ref(),
                        );
                        let [a, b, c, d] = cell.material.to_le_bytes();
                        packed.write_bytes(
                            offset,
                            &[a, b, c, d, cell.custom_slot, cell.solid, cell.liquid],
                        );
                        offset += 7;
                    }
                }
            }
        });
        Some(signals::deferred_once(
            lua,
            ctx,
            single_return(Value::Buffer(packed)),
            move |lua, args| {
                let Some(Value::Buffer(packed)) = args.front() else {
                    return Err(err("Missing voxel snapshot"));
                };
                if packed.len() != 7 * size.iter().product::<usize>() {
                    return Err(err("Invalid voxel snapshot"));
                }
                channel_tables(lua, size, &channels, |x, y, z| {
                    let [a, b, c, d, custom_slot, solid, liquid] =
                        packed.read_bytes(7 * ((x * size[1] + y) * size[2] + z));
                    Cell {
                        material: i32::from_le_bytes([a, b, c, d]),
                        custom_slot,
                        solid,
                        liquid,
                    }
                })
            },
        )?)
    } else {
        None
    };
    let ud = lua.create_userdata(op)?;
    if let Some(signal) = ready {
        ud.set_user_value(signal)?;
    }
    Ok(single_return(Value::UserData(ud)))
}

macro_rules! operation {
    ($name:ident,$mode:ident,$method:literal) => {
        pub(in crate::rust_host::geometry::terrain_voxels) fn $name(
            lua: &Lua,
            ctx: &WorldRef,
            id: &str,
            args: MultiValue,
        ) -> Result<MultiValue> {
            start::<$mode>(lua, ctx, id, args, $method)
        }
    };
}
operation!(read, READ, "ReadVoxelsAsync_beta");
operation!(write, WRITE, "WriteVoxelsAsync_beta");
operation!(modify, MODIFY, "ModifyVoxelsAsync_beta");
operation!(iterate, ITERATE, "IterateVoxelsAsync_beta");

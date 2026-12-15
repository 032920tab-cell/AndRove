//! Compose only decoded image data. The color map controls the coverage of
//! all the maps in a layer, even if the other textures have different sizes.
use super::*;

const MAPS: [&str; 4] = ["ColorMap", "NormalMap", "RoughnessMap", "MetalnessMap"];

fn blend(dst: &mut [u8], src: [u8; 4], alpha: u8) {
    let a = alpha as u32 * 255;
    let b = dst[3] as u32 * (255 - alpha as u32);
    if a == 0 {
        return;
    }
    for c in 0..3 {
        dst[c] = ((src[c] as u32 * a + dst[c] as u32 * b + (a + b) / 2) / (a + b)) as u8;
    }
    dst[3] = ((a + b + 127) / 255) as u8;
}

fn overlay(out: &mut Pixels, source: &Pixels, mask: &Pixels) {
    let sample = |p: &Pixels, x: usize, y: usize| {
        let x = x * p.w / out.w;
        let y = y * p.h / out.h;
        let i = (x + y * p.w) * 4;
        <[u8; 4]>::try_from(&p.data[i..i + 4]).unwrap()
    };
    for y in 0..out.h {
        for x in 0..out.w {
            let color = sample(source, x, y);
            let alpha = sample(mask, x, y)[3];
            let i = (x + y * out.w) * 4;
            blend(&mut out.data[i..i + 4], color, alpha);
        }
    }
}

pub(in crate::rust_host::editable) fn compose(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    args: MultiValue,
) -> Result<MultiValue> {
    let decal = args
        .front()
        .and_then(|o| world::instance_id_in(o, ctx))
        .filter(|id| world::is_a(ctx, id, "Decal"))
        .ok_or_else(|| err("Expected a Decal"))?;
    let layers = options(args.get(1))?.ok_or_else(|| err("Missing layers"))?;
    if !(1..=32).contains(&layers.raw_len()) {
        return Err(err("Expected 1 to 32 layers"));
    }
    let mut outputs: [Option<Image>; 4] = [None, None, None, None];
    let resolve = |val: &Value| -> Result<Image> {
        match source(lua, ctx, Some(val))? {
            Source::Shared(image) => Ok(image),
            Source::Decoded(Some(input)) => Ok(Image(input)),
            Source::Decoded(None) => Err(err("Image memory exhausted")),
        }
    };
    let mut work = 0usize;
    for i in 1..=layers.raw_len() {
        let layer: Table = layers.raw_get(i)?;
        let val: Value = layer.raw_get("ColorMap")?;
        let color = resolve(&val)?;
        color.read(|mask| {
            for (slot, key) in MAPS.iter().enumerate() {
                let val: Value = layer.raw_get(*key)?;
                if val == Value::Nil {
                    continue;
                }
                let src = if slot == 0 {
                    Image(color.0.clone())
                } else {
                    resolve(&val)?
                };
                if outputs[slot].is_none() {
                    let size = mask.data.len();
                    let asset = Object::new(ctx, "EditableImage", size, || {
                        Payload::Image(Pixels {
                            w: mask.w,
                            h: mask.h,
                            data: vec![0; size],
                        })
                    })
                    .ok_or_else(|| err("Image memory exhausted"))?;
                    outputs[slot] = Some(Image(asset));
                }
                src.read(|pixels| {
                    outputs[slot].as_ref().unwrap().write(|out| {
                        work += out.w * out.h;
                        if work > 32 * 1024 * 1024 {
                            return Err(err("Too many texture samples"));
                        }
                        overlay(out, pixels, mask);
                        Ok(())
                    })
                })?;
            }
            Ok(())
        })?;
    }
    // Commit only after all layers and the storage budget have been validated.
    for (slot, key) in MAPS.iter().enumerate() {
        let value = outputs[slot]
            .as_ref()
            .map(|im| im.0.content())
            .unwrap_or_else(|| json!({"$content":{"source_type":0}}));
        world::set_property(lua, ctx, &decal, &format!("{key}Content"), value)?;
    }
    Ok(MultiValue::new())
}

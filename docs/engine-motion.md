# Local character motion and map memory

This work covers the in-VM WorldRoot solver, instance lifetime, and the storage used for local parts and clones. It builds on [the rigid-body and contact work](engine-physics.md). It does not change the renderer, UI, network sender or server authority. All comparisons below are from offline client Scripts, not a live server, and measure a single worker process.

## Behavior and bounds

- Normal locally driven Humanoids use the shared character controller against nearby scene colliders. Stairs, headroom, rotated wedges, slopes, rounded surfaces, trusses, turning and jump clearance have regression scenes. [Humanoid](https://create.roblox.com/docs/reference/engine/classes/Humanoid) rig height, slope settings and rotation flags feed the solver. Material and climb feedback follow the selected contact rather than a constant floor.
- Ground velocity includes linear motion and rotation around the assembly center, including [anchored parts with velocity](https://create.roblox.com/docs/reference/engine/classes/BasePart#Anchored). [GetRelativeVelocityAtFloor](https://create.roblox.com/docs/reference/engine/classes/Humanoid#GetRelativeVelocityAtFloor) uses current root motion minus the last sampled support velocity. Jumping keeps the horizontal component from takeoff until another contact replaces it. When a loose floor sleeps, automatic frames now sweep to the feet even if the root itself is non-collidable. Sleeping characters react to support changes.
- Loose assemblies continue to use the existing pair solver and box bounds. Their motion reaches a rider on the next integration step. High horizontal speeds subdivide up to 32 times, and a fast rise checks overhead clearance. This is bounded local simulation, not a general continuous collision guarantee. The normal walking adapter does not replace custom movers or the other specialized physics states.
- [Destroy](https://create.roblox.com/docs/reference/engine/classes/Instance#Destroy) keeps a parent lock on the retained instance. Removing an entire map no longer leaves a separate permanent set of old IDs. After 1,024 removals, the existing idle collector can finish the current cycle and a fresh one, no more than once per five seconds. It still obeys the existing spare-time checks and 2 ms slice cap. The map does not force a synchronous collection.
- Canonical local transforms and velocities stay numeric. A vector fits inline only if all three components survive a round trip through f32 unchanged. Other values keep full precision or their original encoding. Borrowed JSON views are lazy; exporting a snapshot does not populate all those views. Clones share immutable values, not references that require per-copy remapping. Weak lookup entries are pruned in batches. Creation records retain the pre-registration snapshot even if later edits detach it.

## Reproduction

Run from the checkout root with the locked Rust dependencies and Node.js installed. On the Linux build machine set `CMAKE=/usr/bin/cmake`. Build the two revisions in separate target directories so the workers are not overwritten. Neither a login nor a client session is needed.

```sh
cargo build --release --locked --offline --manifest-path terminal/Cargo.toml --features embedded-worker
node tests/offline-engine.cjs terminal/target/release/rove-terminal
```

The checker accepts scene names after the binary, for example `engine-support engine-platform engine-walk engine-crowd`. It requires matching work counters, completion after the script returns, no reported script errors or warnings, a clean exit and a worker report with no network use. Linux map stages also report RSS, peak RSS, anonymous memory and process CPU ticks. Run the candidate fixtures against both workers for performance comparisons; the movement regression scenes are correctness checks for the new worker only.

## Measurement method

The baseline is `c3159d1e`, prior local engine work, **not the production release**. The candidate is `a5885051`. Both binaries used the same Linux x86-64 host, release profile and embedded worker feature. No rendering, network, players or outside services were involved. Process CPU time is user plus system time, not frames per second. Memory is whole-process resident set size (RSS), not just the Luau heap. Results are workload-specific.

Each pair ran two fresh processes, sequentially, alternating baseline-first and candidate-first within each series. The numbers in each column are independent medians. Percentage changes use the median of paired candidate/baseline ratios, so they can differ from the ratio of the two columns. The raw paired data and worker hashes accompany the report. Treat small differences as noise on a shared machine.

For the three fixed-window scenes the offline harness was `experiments/luaur-worker-bench/run.py` from `e00c2fc6` (blob `43162242`). Each arm had a one-second warm-up, a five-second window, 50 ms samples, and the same client Script and work counters as its pair. Example with the harness and binaries outside the checkout:

```sh
python3 -B /path/to/run.py --baseline /path/to/baseline --candidate /path/to/candidate --mode client --warmup 1 --pairs 5 --duration 5 --sample-interval 0.05 --script rust-client/tests/fixtures/offline-engine-crowd.luau --marker ROVE_BENCH_WORK
```

For map stages, run `tests/offline-engine.cjs` against each worker separately. The parent samples the child on receipt of each stage message. A marker is separated from the next operation by idle frames. CPU ticks are divided by the measured Linux clock tick rate (100 Hz). Peak for these tests is the process high-water mark at the last sample. No script forces garbage collection.

## Results

Baseline → candidate. The first three rows use time-mean RSS and the sampled peak over the measurement window. The last three use RSS and process peak reported at the read or final settled marker. Each row measures a different workload.

| Scene | CPU seconds | RSS, MiB | Peak, MiB |
| --- | ---: | ---: | ---: |
| 96 walkers | 1.04 → 0.62 (-40.4%) | 38.5 → 38.3 (-0.4%) | 38.9 → 38.7 (-0.5%) |
| 320 moving and rotating parts | 0.76 → 0.62 (-18.4%) | 39.5 → 39.2 (-1.3%) | 40.2 → 39.8 (-1.2%) |
| 24,576 pose changes | 1.38 → 1.44 (+1.5%) | 55.5 → 46.3 (-16.5%) | 57.6 → 50.4 (-13.2%) |
| 12,288 parts kept alive | 1.05 → 1.02 (-3.8%) | 72.6 → 58.1 (-19.9%) | 74.2 → 60.0 (-19.3%) |
| Two 6,144-part clones, through readback | 0.88 → 0.52 (-40.9%) | 73.3 → 58.3 (-20.5%) | 93.3 → 80.4 (-13.9%) |
| Three map removals | 1.87 → 1.77 (-5.9%) | 64.7 → 44.4 (-31.4%) | 73.6 → 56.3 (-23.6%) |

- **Walking:** Five pairs. All 96 characters completed 180 frames with 576 checks; CPU savings ranged from 33% to 47%. Median work span was 3.003 s for both workers.
- **Fleet:** Five pairs, 1,920 checks. The moving and rotating bodies also finished in 3.003 s on both workers.
- **Repositioning:** 6,144 parts moved four times. Both workers fired 128 expected events and passed 24,576 checks. Across all 15 pairs the median CPU change was +1.5% (first five: +1.4%; ten confirmation pairs: +3.5%). RAM fell 16.5%. This is the one scene with a measured CPU increase. The same sequence finished in 2.752 seconds on both versions.
- **Resident map:** Three pairs, 12,288 parts kept reachable. Each part’s transform, size and anchoring were read before the final sample.
- **Cloning:** Five pairs. CPU from the template marker until both clones existed went from 0.61 to 0.26 s (57.4% less). The table includes the additional readback of both copies. All three trees stayed reachable. The scene changed one source part between copies and checked the remapped reference in each copy.
- **Removal:** Three pairs. Three rounds each created 4,096 Parts and 4,096 IntValues. After each removal, the scene waited 360 more Heartbeats after the destroyed marker, keeping one handle per round. Final RSS ranged from 64.7–64.8 MiB before and 44.1–44.6 MiB after.

## Verification

The library plus 42 integration targets passed: **2,356 passed, zero failed, 12 ignored**. One additional test requiring authorized live asset delivery was filtered out. The command below uses the same target list.

```sh
cargo test --locked --offline --jobs 2 --manifest-path rust-client/Cargo.toml --lib --test allocator_ownership --test physics_step_cost --no-fail-fast --test clone_large_world --test allocator_reclaim --test character_dynamics --test received_movement \
  --test model_move_to --test model_pivots --test grounded_runtime --test part_queries \
  --test engine_pose_runtime --test transform_notifications --test joint_poses --test attachment_transforms \
  --test humanoid_state_runtime --test humanoid_health_runtime --test animation_poses --test animation_curves \
  --test actor_received_overrides --test animation_assets --test attribute_runtime --test attributes_owned \
  --test bindable_runtime --test bulk_move --test camera_projection --test collection_runtime \
  --test hierarchy_runtime --test instance_destruction --test mass_runtime --test model_scaling \
  --test orbit_runtime --test part_color_runtime --test player_lifecycle --test point_velocity_runtime \
  --test portable_text --test property_alias_runtime --test property_runtime --test received_attributes_runtime \
  --test shared_received_world --test offline_roblox_api --test owned_part_runtime --test rust_host_smoke \
  -- --test-threads=1 --skip authorized_asset_delivery_decodes_a_real_clip
```

The release worker passed all 17 offline scenes (5,594 counted frames in 16 scenes and 126 separate API checks). The new sleeping-support fixture caught a regression even after the explicit-step checks passed. On `452d0f82` the rider fell through a sleeping loose platform to Y=1203. On `a5885051` it stayed at Y=1205, jumped, landed back on the platform and dropped to Y=1203 only after removal. The test uses automatic Heartbeats and does not force a physics step.

The worker measurements are not a live Roblox comparison. The existing bounds on simulated bodies and contacts still apply. Some cases, such as thin obstacles at extreme speeds or very large stacks of moving platforms, remain approximations.

# Vulkan descriptor allocation on Mali

This is the published wgpu-hal 30.0.0 crate with the upstream allocator fix from [wgpu PR 10264](https://github.com/gfx-rs/wgpu/pull/10264) applied to `src/vulkan/descriptor.rs`. The Mali-G925 driver on PKB110 returned `VK_ERROR_FRAGMENTED_POOL` during the first frame. The fix retries in another pool and resets a fragmented pool once its sets have all been released.

Remove the local Cargo patch when the pinned renderer resolves to a wgpu-hal release containing upstream commit `573944a9712a91601c8ed508e615b23cd84a7489`.

# Descriptor layout flags on Huawei Maleoon (experimental)

On HUAWEI MIA-LX9 (Android API 31, Kirin 8020, Maleoon 920C B280,
vendor 0x19e5, device 0x20011000), Vulkan device creation succeeded, but
Bevy's render startup crashed in the vendor driver while creating a bind
group layout from the PBR prepass.

The HAL already creates an empty Vulkan descriptor set layout without a
pNext chain during device initialization (adapter.rs). This candidate
therefore isolates the unnecessary binding-flags pNext chain: append it only
when binding arrays actually require descriptor indexing. Preserve the
original binding counts and shader-stage descriptor budgets; do not inject
a dummy binding. The initial hypothesis that a zero-entry layout itself is
the trigger is not yet established.

The Android startup probe now exercises an empty bind group layout and its
allocation, with validation error scopes and progress markers before the
native calls. A successful probe is not a full rendering test.

Acceptance: release arm64 build, fresh launch and repeated launch on the
affected phone, actual main menu and offline 5v5 match rendering, and
regression checks on other Vulkan adapters. GLES compatibility remains a
separate problem. No changes to assets or graphics settings.

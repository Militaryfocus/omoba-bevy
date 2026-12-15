# Vulkan descriptor allocation on Mali

This is the published wgpu-hal 30.0.0 crate with the upstream allocator fix from [wgpu PR 10264](https://github.com/gfx-rs/wgpu/pull/10264) applied to `src/vulkan/descriptor.rs`. The Mali-G925 driver on PKB110 returned `VK_ERROR_FRAGMENTED_POOL` during the first frame. The fix retries in another pool and resets a fragmented pool once its sets have all been released.

Remove the local Cargo patch when the pinned renderer resolves to a wgpu-hal release containing upstream commit `573944a9712a91601c8ed508e615b23cd84a7489`.

# Empty descriptor set layouts on Huawei Maleoon

A HUAWEI MIA-LX9 (Kirin, Maleoon driver libmaleoon_v200.so, Android 12) crashed with SIGSEGV inside
vkCreateDescriptorSetLayout when Bevy's prepass created its empty bind group layout
(bevy_pbr prepass init_prepass_view_bind_group). src/vulkan/device.rs now gives an empty layout one
placeholder uniform-buffer binding that no shader declares and that is never written (Vulkan requires valid descriptors only where a shader uses them) and chains
VkDescriptorSetLayoutBindingFlagsCreateInfo only for layouts with binding arrays.

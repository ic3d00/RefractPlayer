wgpu-hal 30.0.2 from crates.io (MIT OR Apache-2.0), patched in one line:
src/dx12/dcomp.rs creates its DirectComposition target with topmost = true instead of false,
so the HyperGlass engine can put its target (topmost = false) behind the app scene.
- Skip the WARP software adapter when a hardware GPU exists (auxil/dxgi/factory.rs): may save start-up time on PCs where WARP is slow to start.

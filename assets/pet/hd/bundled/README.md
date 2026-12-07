# Bundled pet HD cache

These lossless WebP files contain the output of Lite's normal super-resolution pipeline for Xiaoke's main sheet and the dance strip. The file names use the same source-content hash and algorithm version as the local cache. Other drawings use the local pipeline. The originals remain under `assets/pet/xiaoke`.

The model is `../realesr-animevideov3.onnx` (SHA-256 `231389f751906dc54bec06a93ed463bd5dfbb576d9fca6bb8d0a2c67ba938356`). Use the 192 × 208 frame grid for the sheet and the tiled move path for dance. Lossless re-encoding must preserve all four channels, including transparent pixels.

To check a release against a freshly computed result, run this from `apps/desktop-lite`:

```sh
cargo test --release --locked --bin hermes-desktop-lite baked_assets_match_local_model_pixels -- --ignored
```

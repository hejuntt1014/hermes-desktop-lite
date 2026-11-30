# 第三方声明

| 素材 | 来源 | 许可 |
| --- | --- | --- |
| Hermes Desktop 背景图 `assets/filler-bg0.jpg`、移动端 `mobile/assets/wallpapers/hermes.webp` 和引用的上游内容 | [Nous Research / Hermes Agent](https://github.com/NousResearch/hermes-agent/tree/f7e2898aaefc8f967dbf7345e3999a65672fe60e/apps/desktop) | [上游 MIT 许可证](https://github.com/NousResearch/hermes-agent/blob/f7e2898aaefc8f967dbf7345e3999a65672fe60e/LICENSE)，版权声明保留在 [LICENSE](LICENSE) 中 |
| Tabler 图标 | [Tabler Icons](https://github.com/tabler/tabler-icons) | [MIT](assets/tabler/LICENSE) |
| Codicon 图标 | [Microsoft / vscode-codicons](https://github.com/microsoft/vscode-codicons) | [CC BY 4.0](assets/codicon/LICENSE)，见 [署名声明](assets/codicon/NOTICE) |
| Phosphor 图标 | [Phosphor Icons](https://github.com/phosphor-icons/core) | [MIT](assets/phosphor/LICENSE) |
| Hermes Lite Display 字体，基于 Bodoni Moda | [Bodoni Moda](https://github.com/indestructible-type/Bodoni) | [SIL Open Font License 1.1](assets/fonts/OFL-BodoniModa.txt) |
| 宠物高清模型 `assets/pet/hd/realesr-animevideov3.onnx`（由官方权重 realesr-animevideov3.pth 导出为 ONNX） | [Real-ESRGAN](https://github.com/xinntao/Real-ESRGAN/releases/tag/v0.2.5.0) | [BSD 3-Clause](assets/pet/hd/LICENSE-realesrgan) |
| ONNX Runtime 1.31.1（Windows 版内嵌官方 `onnxruntime.dll`，取自 NuGet 包 Microsoft.ML.OnnxRuntime；macOS 和 Linux 版静态链接） | [Microsoft ONNX Runtime](https://www.nuget.org/packages/Microsoft.ML.OnnxRuntime/1.31.1) | [MIT](assets/pet/hd/LICENSE-onnxruntime)，及其[第三方声明](assets/pet/hd/ThirdPartyNotices-onnxruntime.txt) |
| 宠物补帧模型 `assets/pet/smooth/rife-v4.25.onnx`（由官方权重 RIFE v4.25 导出为 ONNX，权重以半精度保存；网络结构取自 vs-rife 的移植） | [Practical-RIFE](https://github.com/hzwer/Practical-RIFE)、[vs-rife](https://github.com/HolyWu/vs-rife) | [MIT](assets/pet/smooth/LICENSE-rife)、[MIT](assets/pet/smooth/LICENSE-vs-rife) |

Rust 依赖的具体版本记录在 [Cargo.lock](Cargo.lock) 中，各依赖适用其自身的许可证。

Windows GPT-Live 使用 [LiveKit Rust SDK 的 libwebrtc 绑定](https://github.com/livekit/rust-sdks)和 [WebRTC 原生库](https://github.com/livekit/rust-sdks/releases/tag/webrtc-a545de4)。许可见 [LiveKit](assets/voice/LICENSE-livekit)和 [WebRTC 及其第三方依赖](assets/voice/LICENSE-webrtc.md)。

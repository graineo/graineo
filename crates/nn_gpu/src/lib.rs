//! Neural networks on the graphics card: one building block for every network graineo computes on the card.
//!
//! - **Kernel set** ([`kernels`]): convolution of planar maps as an implicit matrix product (3×3 and 1×1, transposed
//!   2×2 with stride 2, fused bias and LeakyReLU/ReLU; BatchNorm folded into the weights, [`fold_batch_norm`]);
//!   row-major matrix product with bias, activation (GELU, ReLU, LeakyReLU, sigmoid) or residual add; layer norm,
//!   group norm, softmax, attention (windows, relative bias, region masks, heads of 16/32/64, any length), pooling,
//!   bilinear resize and bilinear sampling at points, convolutions and resizing of pixel-major maps of any plane size
//!   (heads of vision transformers), patch merging, im2col, gated pooling, elementwise steps.
//!   f32 throughout (no f16: networks on linear light lose the shadows; not every card has it).
//! - **Recording** ([`Graph`] → [`Model`]): weights uploaded once, every layer recorded as a pass, submissions cut
//!   where the model says ([`Graph::submit`]), so the window gets the card between two of them; a run writes its
//!   inputs, replays, reads its outputs.
//! - **Buffer planning** ([`plan`]): tensors whose lives do not overlap share a buffer.
//! - **Memory** ([`book`]): a model books its bytes in the device's book (`pools::gpu_ledger`) for its life.
//! - **Failures**: any GPU error during a run (validation, out of memory, a lost device, discarded work), a replaced
//!   device, values that are not finite: `Err`; the model's owner computes on the processor (the reference). Nothing
//!   of a failed run reaches a cache.
//! - **Equality**: every kernel is tested against a processor reference (`tests/kernels.rs`); every model keeps its
//!   own equality test against its processor engine (`scripts/gpu-equivalence.sh`, Metal and lavapipe).
//!
//! Users: the neural denoising (`rawdev::ai_denoise_gpu`), TOPIQ (`library::aesthetic::topiq_gpu`), the scene classes
//! (`library::oneformer_gpu`), the depth network (`segment::depth_gpu`). How further
//! networks (OneFormer, LaMa, depth, the SAM encoder) and a translator from ONNX/tract plans fit on it:
//! docs/konzept-nn-gpu-2026-12-12.md.

mod graph;
pub mod kernels;
pub mod plan;

pub use graph::{book, conv_bytes, conv_map_bytes, conv_map_plane, fold_batch_norm, Act, Attention, Conv, ConvMap, Graph, Model, Out, View};

//! The ONNX runtime of the models (the pure-Rust `tract`), the only place of this crate that uses it: the models load
//! and run here, `depth`, `sam` and `inpaint` only prepare inputs and read outputs as plain `f32` tensors.
//!
//! Without the feature `onnx` (the interface of the browser version, where the models do not run) there is no
//! runtime: [`Model::load`] answers [`NO_RUNTIME`]; everything else of the crate stays the same.
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Answer of [`Model::load`] in a build without the runtime.
pub const NO_RUNTIME: &str = "no ONNX runtime in this build";

static THREADS: AtomicUsize = AtomicUsize::new(1);

/// Threads of a model run ([`Model::run`]); 1 until the caller says otherwise. The models of this crate run on a
/// request of the user who waits for the result (a click, the depth or removal tool), so the app passes its
/// performance cores here; work in the background calls [`Model::run_threads`] with its own count.
pub fn set_threads(n: usize) {
    THREADS.store(n.max(1), Ordering::Relaxed);
}

/// Threads of [`Model::run`].
pub fn threads() -> usize {
    THREADS.load(Ordering::Relaxed)
}

/// A dense `f32` tensor, row-major.
#[derive(Clone, Debug, Default)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl Tensor {
    pub fn new(shape: impl Into<Vec<usize>>, data: Vec<f32>) -> Result<Tensor, String> {
        let shape = shape.into();
        if shape.iter().product::<usize>() != data.len() {
            return Err(format!("tensor of shape {shape:?} with {} values", data.len()));
        }
        Ok(Tensor { shape, data })
    }
    pub fn zeros(shape: impl Into<Vec<usize>>) -> Tensor {
        let shape = shape.into();
        let n = shape.iter().product();
        Tensor { shape, data: vec![0.0; n] }
    }
}

/// What the model is told about one input before it is optimized.
pub enum Input {
    /// an `f32` input of this fixed shape
    Shape(Vec<usize>),
    /// an input with this constant value (tract needs some sizes as constants)
    Const(Tensor),
}

/// How a model file is read.
#[derive(Clone, Copy, Default)]
pub struct Options {
    /// ignore the shapes and value infos the export annotates (symbols that would not unify with fixed inputs)
    pub lenient: bool,
}

/// A loaded, optimized model.
#[derive(Clone)]
pub struct Model {
    #[cfg(feature = "onnx")]
    plan: tract::Plan,
}

impl Model {
    /// Reads and optimizes the model file `path` for these inputs.
    pub fn load(path: &Path, inputs: &[Input], options: Options) -> Result<Model, String> {
        #[cfg(feature = "onnx")]
        return tract::load(path, inputs, options).map(|plan| Model { plan });
        #[cfg(not(feature = "onnx"))]
        {
            let _ = (path, inputs, options);
            Err(NO_RUNTIME.into())
        }
    }

    /// One run with the threads of [`set_threads`].
    pub fn run(&self, inputs: Vec<Tensor>) -> Result<Vec<Tensor>, String> {
        self.run_threads(threads(), inputs)
    }

    /// One run with `threads` threads for the matrix products (a pool per thread count, kept).
    pub fn run_threads(&self, threads: usize, inputs: Vec<Tensor>) -> Result<Vec<Tensor>, String> {
        #[cfg(feature = "onnx")]
        return tract::run(&self.plan, threads, inputs);
        #[cfg(not(feature = "onnx"))]
        {
            let _ = (threads, inputs);
            Err(NO_RUNTIME.into())
        }
    }
}

#[cfg(feature = "onnx")]
mod tract {
    use std::path::Path;
    use std::sync::Mutex;

    use tract_linalg::multithread::{Executor, multithread_tract_scope};
    use tract_onnx::prelude::*;

    use super::{Input, Options, Tensor};

    /// shared, cheap to clone
    pub type Plan = std::sync::Arc<TypedSimplePlan>;

    fn err(e: impl std::fmt::Display) -> String {
        // with the chain of causes (tract reports which node and why)
        format!("{e:#}")
    }

    fn tensor(t: Tensor) -> Result<tract_onnx::prelude::Tensor, String> {
        tract_ndarray::ArrayD::from_shape_vec(t.shape, t.data).map(|a| a.into_tensor()).map_err(err)
    }

    pub fn load(path: &Path, inputs: &[Input], options: Options) -> Result<Plan, String> {
        let mut onnx = tract_onnx::onnx();
        if options.lenient {
            onnx = onnx.with_ignore_output_shapes(true).with_ignore_value_info(true);
        }
        let mut model = onnx.model_for_path(path).map_err(err)?;
        for (i, input) in inputs.iter().enumerate() {
            let fact: InferenceFact = match input {
                Input::Shape(s) => f32::fact(s.as_slice()).into(),
                Input::Const(t) => InferenceFact::from(tensor(t.clone())?),
            };
            model = model.with_input_fact(i, fact).map_err(err)?;
        }
        model.into_optimized().map_err(err)?.into_runnable().map_err(err)
    }

    fn executor(threads: usize) -> Executor {
        static POOL: Mutex<Option<(usize, Executor)>> = Mutex::new(None);
        if threads <= 1 {
            return Executor::SingleThread;
        }
        let mut g = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, e)) = g.as_ref().filter(|(k, _)| *k == threads) {
            return e.clone();
        }
        let e = Executor::multithread_with_name(threads, "onnx");
        *g = Some((threads, e.clone()));
        e
    }

    pub fn run(plan: &Plan, threads: usize, inputs: Vec<Tensor>) -> Result<Vec<Tensor>, String> {
        let inputs: TVec<TValue> = inputs.into_iter().map(|t| tensor(t).map(Into::into)).collect::<Result<_, _>>()?;
        let out = if threads <= 1 { plan.run(inputs) } else { multithread_tract_scope(executor(threads), || plan.run(inputs)) }.map_err(err)?;
        out.iter()
            .map(|v| {
                let a = v.to_plain_array_view::<f32>().map_err(err)?;
                Ok(Tensor { shape: a.shape().to_vec(), data: a.iter().copied().collect() })
            })
            .collect()
    }
}

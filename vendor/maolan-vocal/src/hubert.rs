//! Native content encoder for the 12-layer HuBERT checkpoint used by RVC v2.
use crate::native::Weights;
use anyhow::{Result, ensure};
use burn::tensor::{
    Device, Tensor, TensorData,
    activation::{gelu, softmax},
    module::conv1d,
    ops::ConvOptions,
};
use std::path::Path;

pub struct HubertEncoder {
    weights: Weights,
}

impl HubertEncoder {
    pub fn load(path: impl AsRef<Path>, device: Device) -> Result<Self> {
        Ok(Self {
            weights: Weights::load(path.as_ref(), device)?,
        })
    }

    fn weight1(&self, name: &str, shape: [usize; 1]) -> Result<Tensor<1>> {
        let tensor = self.weights.w1(name)?;
        ensure!(tensor.dims() == shape, "invalid HuBERT shape for {name}");
        Ok(tensor)
    }

    fn weight2(&self, name: &str, shape: [usize; 2]) -> Result<Tensor<2>> {
        let tensor = self.weights.w2(name)?;
        ensure!(tensor.dims() == shape, "invalid HuBERT shape for {name}");
        Ok(tensor)
    }

    fn weight3(&self, name: &str, shape: [usize; 3]) -> Result<Tensor<3>> {
        let tensor = self.weights.w3(name)?;
        ensure!(tensor.dims() == shape, "invalid HuBERT shape for {name}");
        Ok(tensor)
    }

    fn linear(&self, x: Tensor<2>, name: &str, width: usize) -> Result<Tensor<2>> {
        let w = self.weight2(&format!("{name}.weight"), [width, x.dims()[1]])?;
        Ok(x.matmul(w.transpose())
            + self
                .weight1(&format!("{name}.bias"), [width])?
                .reshape([1, width]))
    }

    fn norm(&self, x: Tensor<2>, name: &str) -> Result<Tensor<2>> {
        let width = x.dims()[1];
        let centered = x.clone() - x.mean_dim(1);
        let var = centered.clone().square().mean_dim(1);
        Ok(centered / (var + 1e-5).sqrt()
            * self
                .weight1(&format!("{name}.weight"), [width])?
                .reshape([1, width])
            + self
                .weight1(&format!("{name}.bias"), [width])?
                .reshape([1, width]))
    }

    /// Returns [frames, 768] content features from mono 16 kHz audio.
    pub fn encode(&self, samples: &[f32]) -> Result<Tensor<2>> {
        self.encode_version(samples, false)
    }
    pub(crate) fn encode_version(&self, samples: &[f32], v1: bool) -> Result<Tensor<2>> {
        ensure!(
            samples.len() >= 400,
            "HuBERT needs at least 400 samples at 16 kHz"
        );
        let mut x = Tensor::from_data(
            TensorData::new(samples.to_vec(), [1, 1, samples.len()]),
            &self.weights.device,
        );
        for (i, (kernel, stride)) in [(10, 5), (3, 2), (3, 2), (3, 2), (3, 2), (2, 2), (2, 2)]
            .into_iter()
            .enumerate()
        {
            let prefix = format!("feature_extractor.conv_layers.{i}");
            let w = self.weight3(&format!("{prefix}.conv.weight"), [512, x.dims()[1], kernel])?;
            x = conv1d(
                x,
                w,
                None,
                ConvOptions::new_with_padding([stride], [(0, 0)], [1], 1),
            );
            if i == 0 {
                let centered = x.clone() - x.mean_dim(2);
                let var = centered.clone().square().mean_dim(2);
                x = centered / (var + 1e-5).sqrt()
                    * self
                        .weight1(&format!("{prefix}.layer_norm.weight"), [512])?
                        .reshape([1, 512, 1])
                    + self
                        .weight1(&format!("{prefix}.layer_norm.bias"), [512])?
                        .reshape([1, 512, 1]);
            }
            x = gelu(x);
        }
        let frames = x.dims()[2];
        let x = self.norm(
            x.reshape([512, frames]).transpose(),
            "feature_projection.layer_norm",
        )?;
        let x = self.linear(x, "feature_projection.projection", 768)?;
        let prefix = "encoder.pos_conv_embed.conv";
        let v = self.weight3(
            &format!("{prefix}.parametrizations.weight.original1"),
            [768, 48, 128],
        )?;
        let g = self.weight3(
            &format!("{prefix}.parametrizations.weight.original0"),
            [1, 1, 128],
        )?;
        let magnitude = v.clone().square().sum_dim(0).sum_dim(1).sqrt();
        let bias = self.weight1(&format!("{prefix}.bias"), [768])?;
        let pos = conv1d(
            x.clone().transpose().reshape([1, 768, frames]),
            v * (g / magnitude),
            Some(bias),
            ConvOptions::new_with_padding([1], [(64, 63)], [1], 16),
        );
        let mut x = self.norm(
            x + gelu(pos.reshape([768, frames]).transpose()),
            "encoder.layer_norm",
        )?;
        for i in 0..if v1 { 9 } else { 12 } {
            let prefix = format!("encoder.layers.{i}");
            let project = |name: &str| -> Result<Tensor<3>> {
                Ok(self
                    .linear(x.clone(), &format!("{prefix}.attention.{name}_proj"), 768)?
                    .reshape([frames, 12, 64])
                    .swap_dims(0, 1))
            };
            let scores = project("q")?.matmul(project("k")?.swap_dims(1, 2)) / 8.;
            let context = softmax(scores, 2)
                .matmul(project("v")?)
                .swap_dims(0, 1)
                .reshape([frames, 768]);
            x = self.norm(
                x + self.linear(context, &format!("{prefix}.attention.out_proj"), 768)?,
                &format!("{prefix}.layer_norm"),
            )?;
            let hidden = gelu(self.linear(
                x.clone(),
                &format!("{prefix}.feed_forward.intermediate_dense"),
                3072,
            )?);
            x = self.norm(
                x + self.linear(hidden, &format!("{prefix}.feed_forward.output_dense"), 768)?,
                &format!("{prefix}.final_layer_norm"),
            )?;
        }
        if v1 {
            self.linear(x, "final_proj", 256)
        } else {
            Ok(x)
        }
    }
}

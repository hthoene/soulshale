//! `NoiseStack` (octaves of one noise kind summed with frequency and amplitude) and
//! `LegacyFbmInitializer` (the octave layout of the old nether biome noises).
//!
//! Vanilla's `NoiseStack.Builder.build()` picks `NoiseStack.Perlin` when every layer is a
//! `PerlinNoise`, `NoiseStack.SmearedPerlin` when every layer is a `SmearedPerlinNoise`, and the
//! plain `NoiseStack` otherwise; all three compute the same values. Here the layer type is a
//! type parameter, so each stack runs its octaves' loops without dynamic dispatch.

use soulshale_base::jcast;
use soulshale_base::jmath;
use soulshale_base::random::RandomSource;

use super::perlin::PerlinNoise;
use crate::interval::Interval;
use crate::volume::DensityVolume;

/// How many points [`Octave::get_lanes`] samples together.
pub(crate) const POINT_LANES: usize = 8;

/// [`POINT_LANES`] points.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PointLanes {
    pub x: [f64; POINT_LANES],
    pub y: [f64; POINT_LANES],
    pub z: [f64; POINT_LANES],
}

impl PointLanes {
    /// `get` at every point.
    #[inline(always)]
    pub fn each(&self, get: impl Fn(f64, f64, f64) -> f32) -> [f32; POINT_LANES] {
        std::array::from_fn(|i| get(self.x[i], self.y[i], self.z[i]))
    }
}

/// One noise kind that can be a layer of a [`NoiseStack`] (the `Noise` interface).
pub(super) trait Octave {
    /// `range()`.
    fn range(&self) -> Interval;
    /// `get(x, y, z)`.
    fn get(&self, x: f64, y: f64, z: f64) -> f32;
    /// `get` at every point of `points`.
    fn get_lanes(&self, points: &PointLanes) -> [f32; POINT_LANES] {
        points.each(|x, y, z| self.get(x, y, z))
    }
    /// The octave for the eight-lane kernel, if it runs there ([`super::columns`]).
    #[cfg(target_arch = "x86_64")]
    fn lanes(&self) -> Option<super::columns::LaneOctave<'_>> {
        None
    }
    /// `get(x, y)`.
    fn get2(&self, x: f64, y: f64) -> f32;
    /// `addToVolume(buffer, volume, xzScale, yScale, amplitude)`.
    fn add_to_volume(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    );
    /// `add_to_volume` at the points of `mask` only.
    fn add_to_volume_masked(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[bool],
    );
}

/// `NoiseStack.Layer`.
#[derive(Clone, Debug)]
pub(super) struct Layer<N> {
    pub noise: N,
    pub frequency: f64,
    pub amplitude: f32,
}

/// Layers summed in order (`NoiseStack`).
#[derive(Clone, Debug)]
pub(super) struct NoiseStack<N> {
    layers: Box<[Layer<N>]>,
    range: Interval,
}

impl<N: Octave> NoiseStack<N> {
    /// `NoiseStack.Builder.build()` of the given layers.
    pub fn new(layers: Vec<Layer<N>>) -> Self {
        let mut range = Interval::of_exact(0.0);
        for layer in &layers {
            range = range + layer.noise.range() * Interval::of_exact(layer.amplitude);
        }
        Self {
            layers: layers.into_boxed_slice(),
            range,
        }
    }

    /// The layers with frequency and amplitude scaled (`Builder.addStack(stack, frequency,
    /// amplitude)`).
    pub fn into_scaled(self, frequency: f64, amplitude: f32) -> impl Iterator<Item = Layer<N>> {
        self.layers.into_iter().map(move |layer| Layer {
            noise: layer.noise,
            frequency: layer.frequency * frequency,
            amplitude: layer.amplitude * amplitude,
        })
    }
}

impl<N: Octave> NoiseStack<N> {
    /// `add_to_volume` of all layers together on a CPU with AVX2; `false`, with nothing done,
    /// where that does not work.
    #[cfg(target_arch = "x86_64")]
    fn add_lanes(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        scale: (f64, f64),
        amplitude: f32,
        mask: Option<&[bool]>,
    ) -> bool {
        let Some(avx2) = super::lanes::avx2() else {
            return false;
        };
        if self
            .layers
            .iter()
            .any(|layer| layer.noise.lanes().is_none())
        {
            return false;
        }
        let layers = self.layers.iter();
        let layers = layers.filter_map(|layer| Some((layer, layer.noise.lanes()?)));
        super::columns::add_stack(avx2, layers, buffer, volume, scale, amplitude, mask)
    }

    #[cfg(not(target_arch = "x86_64"))]
    #[expect(clippy::unused_self, reason = "called like the version for x86-64")]
    fn add_lanes(
        &self,
        _: &mut [f32],
        _: &DensityVolume,
        _: (f64, f64),
        _: f32,
        _: Option<&[bool]>,
    ) -> bool {
        false
    }
}

impl<N: Octave> Octave for NoiseStack<N> {
    fn range(&self) -> Interval {
        self.range
    }

    fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut value = 0.0_f32;
        for layer in &self.layers {
            let f = layer.frequency;
            value += layer.amplitude * layer.noise.get(x * f, y * f, z * f);
        }
        value
    }

    fn get_lanes(&self, points: &PointLanes) -> [f32; POINT_LANES] {
        let mut values = [0.0_f32; POINT_LANES];
        for layer in &self.layers {
            let f = layer.frequency;
            let scaled = PointLanes {
                x: points.x.map(|x| x * f),
                y: points.y.map(|y| y * f),
                z: points.z.map(|z| z * f),
            };
            let layer_values = layer.noise.get_lanes(&scaled);
            for (value, layer_value) in values.iter_mut().zip(layer_values) {
                *value += layer.amplitude * layer_value;
            }
        }
        values
    }

    fn get2(&self, x: f64, y: f64) -> f32 {
        let mut value = 0.0_f32;
        for layer in &self.layers {
            let f = layer.frequency;
            value += layer.amplitude * layer.noise.get2(x * f, y * f);
        }
        value
    }

    fn add_to_volume(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    ) {
        if self.add_lanes(buffer, volume, (xz_scale, y_scale), amplitude, None) {
            return;
        }
        for layer in &self.layers {
            let f = layer.frequency;
            layer.noise.add_to_volume(
                buffer,
                volume,
                xz_scale * f,
                y_scale * f,
                amplitude * layer.amplitude,
            );
        }
    }

    fn add_to_volume_masked(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[bool],
    ) {
        if self.add_lanes(buffer, volume, (xz_scale, y_scale), amplitude, Some(mask)) {
            return;
        }
        for layer in &self.layers {
            let f = layer.frequency;
            layer.noise.add_to_volume_masked(
                buffer,
                volume,
                xz_scale * f,
                y_scale * f,
                amplitude * layer.amplitude,
                mask,
            );
        }
    }
}

/// `LegacyFbmInitializer.createForLegacyNetherBiome(random, firstOctave, amplitudes)`.
///
/// Panics where Vanilla throws (amplitudes with positive octaves).
pub(super) fn legacy_nether_biome_stack(
    random: &mut impl RandomSource,
    first_octave: i32,
    amplitudes: &[f64],
) -> NoiseStack<PerlinNoise> {
    let octaves = jcast::len(amplitudes.len());
    let zero_octave_index = -first_octave;
    let mut levels: Vec<Option<PerlinNoise>> = (0..octaves).map(|_| None).collect();
    let zero_octave = PerlinNoise::new(random);
    if (0..octaves).contains(&zero_octave_index)
        && amplitudes[jcast::index(zero_octave_index)] != 0.0
    {
        levels[jcast::index(zero_octave_index)] = Some(zero_octave);
    }
    for i in (0..zero_octave_index).rev() {
        if i < octaves && amplitudes[jcast::index(i)] != 0.0 {
            levels[jcast::index(i)] = Some(PerlinNoise::new(random));
        } else {
            // `skipOctave`
            random.consume_count(262);
        }
    }
    let created = levels.iter().filter(|l| l.is_some()).count();
    let non_zero = amplitudes.iter().filter(|&&a| a != 0.0).count();
    assert!(
        created == non_zero,
        "Failed to create correct number of noise levels for given non-zero amplitudes"
    );
    assert!(
        zero_octave_index >= octaves - 1,
        "Positive octaves are temporarily disabled"
    );
    let mut factor = jmath::pow(2.0, f64::from(-zero_octave_index));
    let mut value_factor =
        jmath::pow(2.0, f64::from(octaves - 1)) / (jmath::pow(2.0, f64::from(octaves)) - 1.0);
    let mut layers = Vec::with_capacity(non_zero);
    for (level, &amplitude) in levels.into_iter().zip(amplitudes) {
        if let Some(noise) = level {
            layers.push(Layer {
                noise,
                frequency: factor,
                amplitude: jcast::d2f(value_factor * amplitude),
            });
        }
        factor *= 2.0;
        value_factor /= 2.0;
    }
    NoiseStack::new(layers)
}

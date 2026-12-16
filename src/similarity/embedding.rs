//! Optional local embeddings. Never send source or put raw model vectors in
//! the report. Keep an absent vector distinct from a cosine of zero.
use crate::cli::Failure;
use crate::design::Design;
use camino::Utf8Path;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    revision: String,
    model: String,
    vectors: Vec<Vector>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vector {
    function: usize,
    values: Vec<f64>,
}

#[derive(Debug, Default, Serialize)]
pub(super) struct Embeddings {
    pub model: Option<String>,
    pub dimensions: usize,
    pub count: usize,
    pub restricted: bool,
    #[serde(skip)]
    rows: BTreeMap<usize, Vec<f64>>,
}

impl Embeddings {
    pub fn load(file: Option<&Utf8Path>, design: &Design) -> Result<Self, Failure> {
        let Some(path) = file else {
            return Ok(Self::default());
        };
        let input: Input =
            serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(path)?))
                .map_err(|e| format!("{path}: {e}"))?;
        if input.revision != design.revision {
            return Err(
                "embeddings describe a different graph; regenerate for this revision".into(),
            );
        }
        if input.model.trim().is_empty() || input.vectors.is_empty() {
            return Err("embeddings require a model ID and non-empty vectors".into());
        }
        let mut result = Self {
            model: Some(input.model),
            dimensions: input.vectors[0].values.len(),
            count: input.vectors.len(),
            ..Default::default()
        };
        for row in input.vectors {
            result.add(row, design)?;
        }
        // Avoid an accidental all-pairs dense scan. Exact focused queries
        // are available even if the overview only scores sparse candidates.
        result.restricted = result
            .count
            .saturating_mul(result.count)
            .saturating_mul(result.dimensions)
            > 200_000_000;
        Ok(result)
    }

    fn add(&mut self, row: Vector, design: &Design) -> Result<(), Failure> {
        let id = row.function;
        if !design.profiles.contains_key(&id) || self.rows.contains_key(&id) {
            return Err(format!("unknown or duplicate embedding function {id}").into());
        }
        if row.values.len() != self.dimensions {
            return Err(format!("inconsistent embedding dimensions for function {id}").into());
        }
        self.rows.insert(id, unit(row.values)?);
        Ok(())
    }

    pub fn seeds(&self, id: usize, candidates: &mut BTreeSet<usize>) {
        if !self.restricted && self.rows.contains_key(&id) {
            candidates.extend(self.rows.keys().copied());
        }
    }

    pub fn cosine(&self, a: usize, b: usize) -> Option<f64> {
        let left = self.rows.get(&a)?;
        let right = self.rows.get(&b)?;
        Some(
            left.iter()
                .zip(right)
                .map(|(x, y)| x * y)
                .sum::<f64>()
                .clamp(-1.0, 1.0),
        )
    }
}

fn unit(mut v: Vec<f64>) -> Result<Vec<f64>, Failure> {
    let scale = v.iter().map(|x| x.abs()).fold(0.0, f64::max);
    if scale == 0.0 || v.iter().any(|x| !x.is_finite()) {
        return Err("embeddings must be non-zero finite vectors".into());
    }
    let norm = v.iter().map(|x| (x / scale).powi(2)).sum::<f64>().sqrt();
    for x in &mut v {
        *x = (*x / scale) / norm;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizing_keeps_valid_extreme_values_and_rejects_empty_directions() {
        assert!(unit(vec![0.0, 0.0]).is_err());
        assert!(unit(vec![]).is_err());
        assert!(unit(vec![f64::NAN]).is_err());
        assert!(unit(vec![f64::INFINITY]).is_err());
        for v in [1e-300, 1e300] {
            let result = unit(vec![v, -v]).unwrap();
            assert!((result[0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
            assert_eq!(result[0], -result[1]);
        }
    }
}

//! A single exact search scans all production functions, including hits
//! that did not fit the bounded overview embedded in Space.
use crate::cli::{Failure, say};
use crate::quality::Review;
use crate::similarity::{Axis, Feature, Pair, Scores};
use pion::symbols::insights::Site;
use serde::Serialize;

#[derive(clap::Args)]
pub struct Query {
    /// Inspect a function by PATH:LINE (definition), qualified name or symbol ID
    #[arg(long, value_name = "FUNCTION")]
    near: Option<String>,
    /// Inspect exactly this pair, including a zero or unavailable comparison
    #[arg(long, requires = "near", value_name = "FUNCTION")]
    against: Option<String>,
    /// Rank neighbors by this cosine. Defaults to structure
    #[arg(long, requires = "near", value_enum)]
    axis: Option<Axis>,
    /// Require at least N shared features for a ranked search (except meaning)
    #[arg(long, requires = "near", conflicts_with = "against", value_name = "N", value_parser=clap::value_parser!(u32).range(1..))]
    min_shared: Option<u32>,
}

#[derive(Serialize)]
struct Function<'a> {
    id: usize,
    name: &'a str,
    site: &'a Site,
}

#[derive(Serialize)]
struct Neighbor<'a> {
    function: Function<'a>,
    cosine: Option<f64>,
    distance: Option<f64>,
    direct: bool,
    scores: Scores,
    shared_count: Option<usize>,
    shared: Vec<String>,
}

#[derive(Serialize)]
struct ResultSet<'a> {
    revision: &'a str,
    model: Option<&'a str>,
    axis: Axis,
    source: Function<'a>,
    comparable: usize,
    neighbors: Vec<Neighbor<'a>>,
}

fn function(review: &Review, id: usize) -> Function<'_> {
    let s = &review.graph.symbols[id];
    Function {
        id,
        name: &s.name,
        site: s.site.as_ref().expect("matched production function"),
    }
}

fn resolve(review: &Review, selector: &str) -> Result<usize, Failure> {
    let mut matches = review
        .quality
        .design
        .profiles
        .keys()
        .copied()
        .filter(|&id| {
            let f = function(review, id);
            selector.parse::<usize>().ok() == Some(id)
                || f.name.trim_end_matches("()") == selector.trim_end_matches("()")
                || format!("{}:{}", f.site.path, f.site.line) == selector
        });
    match (matches.next(), matches.next()) {
        (Some(id), None) => Ok(id),
        (None, _) => Err(format!(
            "no production function at {selector:?}; use a definition line, qualified name or ID"
        )
        .into()),
        _ => Err(format!("ambiguous function {selector:?}; use a unique symbol ID").into()),
    }
}

fn explain(review: &Review, pair: &Pair) -> Vec<String> {
    let graph = &review.graph;
    let mut shared: Vec<_> = pair
        .shared
        .iter()
        .map(|&f| match f {
            Feature::Caller(id) => format!("called or referenced by {}", graph.symbols[id].name),
            Feature::Reference(id) => format!("uses {}", graph.symbols[id].name),
            Feature::Resource(id) => format!("data {}", review.quality.design.resources[id].name),
            Feature::Test(id) => format!("test {}", graph.symbols[id].name),
            Feature::Check(id) => format!("invariant {}", review.quality.checks[id].id),
        })
        .collect();
    if let Some(i) = pair.history_pair {
        let entry = &graph.history.as_ref().unwrap().pairs[i];
        shared.push(format!(
            "files changed together in {} commits",
            entry.shared
        ));
    }
    shared
}

fn neighbor(review: &Review, source: usize, id: usize, axis: Axis) -> Neighbor<'_> {
    let pair = review.quality.similarity.pair(&review.graph, source, id);
    let cosine = pair.scores.get(axis);
    Neighbor {
        function: function(review, id),
        cosine,
        distance: cosine.map(|n| 1.0 - n),
        direct: pair.direct,
        scores: pair.scores,
        shared_count: pair.shared_counts.get(axis),
        shared: explain(review, &pair),
    }
}

impl Query {
    fn include(&self, axis: Axis, score: f64, count: Option<usize>) -> bool {
        matches!(axis, Axis::Meaning)
            || (score > 0.0 && count.unwrap_or_default() >= self.min_shared.unwrap_or(1) as usize)
    }

    pub fn requested(&self) -> bool {
        self.near.is_some()
    }

    fn search<'a>(&self, review: &'a Review, limit: usize) -> Result<ResultSet<'a>, Failure> {
        let axis = self.axis.unwrap_or(Axis::Structure);
        if self.min_shared.is_some() && matches!(axis, Axis::Meaning) {
            return Err("--min-shared cannot count features of model embeddings".into());
        }
        let source = resolve(review, self.near.as_deref().ok_or("missing --near")?)?;
        let similarity = &review.quality.similarity;
        let mut result = ResultSet {
            revision: &review.quality.design.revision,
            model: similarity.model(),
            axis,
            source: function(review, source),
            comparable: 0,
            neighbors: vec![],
        };
        if let Some(target) = &self.against {
            let id = resolve(review, target)?;
            let row = neighbor(review, source, id, axis);
            result.comparable = usize::from(row.cosine.is_some());
            result.neighbors.push(row);
            return Ok(result);
        }
        let (comparable, hits) = self.rank(review, source, axis, limit);
        result.comparable = comparable;
        result.neighbors = hits
            .into_iter()
            .map(|(_, id)| neighbor(review, source, id, axis))
            .collect();
        Ok(result)
    }

    fn rank(
        &self,
        review: &Review,
        source: usize,
        axis: Axis,
        limit: usize,
    ) -> (usize, Vec<(f64, usize)>) {
        let similarity = &review.quality.similarity;
        let mut comparable = 0;
        let mut hits = Vec::new();
        for &id in review
            .quality
            .design
            .profiles
            .keys()
            .filter(|&&i| i != source)
        {
            let (scores, counts) = similarity.measure(&review.graph, source, id);
            if let Some(score) = scores.get(axis) {
                comparable += 1;
                if self.include(axis, score, counts.get(axis)) {
                    hits.push((score, id));
                }
            }
        }
        let order = |a: &(f64, usize), b: &(f64, usize)| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1));
        if hits.len() > limit {
            hits.select_nth_unstable_by(limit, order);
            hits.truncate(limit);
        }
        hits.sort_unstable_by(order);
        (comparable, hits)
    }

    pub fn print(&self, review: &Review, json: bool, limit: usize) -> Result<(), Failure> {
        let result = self.search(review, limit)?;
        if json {
            say!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        say!(
            "{}  {:?}  {} comparable",
            result.source.name,
            result.axis,
            result.comparable
        );
        if result.neighbors.is_empty() {
            say!("No neighbors to show. Check the available evidence and --limit.");
        }
        for n in &result.neighbors {
            let f = &n.function;
            let score = n.cosine.map_or_else(
                || "unavailable".into(),
                |c| format!("cosine {c:.4}  distance {:.4}", 1.0 - c),
            );
            let shared = n
                .shared_count
                .map(|n| format!("  shared {n}"))
                .unwrap_or_default();
            let relation = if n.direct {
                "direct reference"
            } else {
                "no direct reference"
            };
            say!(
                "  {}{}  {}:{}  {}  ({relation})",
                score,
                shared,
                f.site.path,
                f.site.line,
                f.name
            );
            for text in &n.shared {
                say!("    {text}");
            }
        }
        Ok(())
    }
}

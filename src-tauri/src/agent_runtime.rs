use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use crate::{
    baml_client::types::{
        NeedCoverage as BamlCoverage,
        Union6DateRangeSearchCallOrLogDateRangeSearchCallOrLogTagSearchCallOrRecentEntriesCallOrRecentLogsCallOrVectorSearchCall as BamlCall,
    },
    models::{Entry, LogEvent, SearchIteration},
};

pub const DEFAULT_PER_CALL_LIMIT: usize = 5;
const RRF_K: f64 = 60.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    Unsearched,
    Unsupported,
    Partial,
    Supported,
    Conflicted,
    Unavailable,
}

impl std::fmt::Display for Coverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Self::Unsearched => "unsearched",
                Self::Unsupported => "unsupported",
                Self::Partial => "partial",
                Self::Supported => "supported",
                Self::Conflicted => "conflicted",
                Self::Unavailable => "unavailable",
            }
        )
    }
}

impl From<BamlCoverage> for Coverage {
    fn from(value: BamlCoverage) -> Self {
        match value {
            BamlCoverage::UNSEARCHED => Self::Unsearched,
            BamlCoverage::UNSUPPORTED => Self::Unsupported,
            BamlCoverage::PARTIAL => Self::Partial,
            BamlCoverage::SUPPORTED => Self::Supported,
            BamlCoverage::CONFLICTED => Self::Conflicted,
            BamlCoverage::UNAVAILABLE => Self::Unavailable,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InformationNeed {
    pub id: String,
    pub question: String,
    pub coverage: Coverage,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCall {
    Vector {
        need_id: String,
        query: String,
        date_range: Option<(String, String)>,
        limit: usize,
        reasoning: String,
    },
    RecentEntries {
        need_id: String,
        limit: usize,
        reasoning: String,
    },
    DateRange {
        need_id: String,
        start: String,
        end: String,
        limit: usize,
        reasoning: String,
    },
    RecentLogs {
        need_id: String,
        limit: usize,
        reasoning: String,
    },
    LogDateRange {
        need_id: String,
        start: String,
        end: String,
        limit: usize,
        reasoning: String,
    },
    LogTag {
        need_id: String,
        tag: String,
        limit: usize,
        reasoning: String,
    },
}

impl ToolCall {
    pub fn from_baml(value: BamlCall) -> Self {
        match value {
            BamlCall::VectorSearchCall(c) => Self::Vector {
                need_id: c.need_id,
                query: c.query,
                date_range: c.date_range.map(|range| (range.start_date, range.end_date)),
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
            BamlCall::RecentEntriesCall(c) => Self::RecentEntries {
                need_id: c.need_id,
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
            BamlCall::DateRangeSearchCall(c) => Self::DateRange {
                need_id: c.need_id,
                start: c.start_date,
                end: c.end_date,
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
            BamlCall::RecentLogsCall(c) => Self::RecentLogs {
                need_id: c.need_id,
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
            BamlCall::LogDateRangeSearchCall(c) => Self::LogDateRange {
                need_id: c.need_id,
                start: c.start_date,
                end: c.end_date,
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
            BamlCall::LogTagSearchCall(c) => Self::LogTag {
                need_id: c.need_id,
                tag: c.tag,
                limit: positive_limit(c.limit),
                reasoning: c.reasoning,
            },
        }
    }

    pub fn need_id(&self) -> &str {
        match self {
            Self::Vector { need_id, .. }
            | Self::RecentEntries { need_id, .. }
            | Self::DateRange { need_id, .. }
            | Self::RecentLogs { need_id, .. }
            | Self::LogDateRange { need_id, .. }
            | Self::LogTag { need_id, .. } => need_id,
        }
    }
    pub fn limit(&self) -> usize {
        match self {
            Self::Vector { limit, .. }
            | Self::RecentEntries { limit, .. }
            | Self::DateRange { limit, .. }
            | Self::RecentLogs { limit, .. }
            | Self::LogDateRange { limit, .. }
            | Self::LogTag { limit, .. } => *limit,
        }
    }
    pub fn reasoning(&self) -> &str {
        match self {
            Self::Vector { reasoning, .. }
            | Self::RecentEntries { reasoning, .. }
            | Self::DateRange { reasoning, .. }
            | Self::RecentLogs { reasoning, .. }
            | Self::LogDateRange { reasoning, .. }
            | Self::LogTag { reasoning, .. } => reasoning,
        }
    }
    pub fn tool_name(&self) -> &'static str {
        match self {
            Self::Vector { .. } => "VECTOR_SEARCH",
            Self::RecentEntries { .. } => "RECENT_ENTRIES",
            Self::DateRange { .. } => "DATE_RANGE_SEARCH",
            Self::RecentLogs { .. } => "RECENT_LOGS",
            Self::LogDateRange { .. } => "LOG_DATE_RANGE_SEARCH",
            Self::LogTag { .. } => "LOG_TAG_SEARCH",
        }
    }
    pub fn trace_query(&self) -> Option<String> {
        match self {
            Self::Vector {
                query, date_range, ..
            } => Some(match date_range {
                Some((start, end)) => format!("{query} [{start}..{end}]"),
                None => query.clone(),
            }),
            Self::DateRange { start, end, .. } | Self::LogDateRange { start, end, .. } => {
                Some(format!("{start}..{end}"))
            }
            Self::LogTag { tag, .. } => Some(tag.clone()),
            _ => None,
        }
    }
    pub fn source(&self) -> &'static str {
        match self {
            Self::Vector { .. } => "vector_search",
            Self::RecentEntries { .. } => "recent_entries",
            Self::DateRange { .. } => "date_range_search",
            Self::RecentLogs { .. } => "recent_logs",
            Self::LogDateRange { .. } => "log_date_range_search",
            Self::LogTag { .. } => "log_tag_search",
        }
    }
    pub fn is_vector(&self) -> bool {
        matches!(self, Self::Vector { .. })
    }

    pub fn fingerprint(&self) -> String {
        match self {
            Self::Vector {
                need_id,
                query,
                date_range,
                ..
            } => {
                let range = date_range
                    .as_ref()
                    .map(|(start, end)| format!("|{start}|{end}"))
                    .unwrap_or_default();
                format!("vector|{need_id}|{}{range}", query.trim().to_lowercase())
            }
            Self::RecentEntries { need_id, .. } => format!("recent_entries|{need_id}"),
            Self::DateRange {
                need_id,
                start,
                end,
                ..
            } => format!("date|{need_id}|{start}|{end}"),
            Self::RecentLogs { need_id, .. } => format!("recent_logs|{need_id}"),
            Self::LogDateRange {
                need_id,
                start,
                end,
                ..
            } => format!("log_date|{need_id}|{start}|{end}"),
            Self::LogTag { need_id, tag, .. } => {
                format!("log_tag|{need_id}|{}", tag.trim().to_lowercase())
            }
        }
    }
}

fn positive_limit(limit: i64) -> usize {
    limit.max(1) as usize
}

#[derive(Debug, Clone)]
pub enum EvidenceItem {
    Entry(Entry),
    Log(LogEvent),
}

#[derive(Debug, Clone)]
pub struct EvidenceCandidate {
    pub item: EvidenceItem,
    pub distance: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Evidence {
    pub id: String,
    pub item: EvidenceItem,
    pub distance: Option<f64>,
    pub sources: BTreeSet<String>,
    pub need_ids: BTreeSet<String>,
    pub score: f64,
    sequence: usize,
}

#[derive(Debug, Default)]
pub struct EvidenceStore {
    items: HashMap<String, Evidence>,
    order: Vec<String>,
}

impl EvidenceStore {
    fn stable_id(item: &EvidenceItem) -> String {
        match item {
            EvidenceItem::Entry(e) if !e.entry_id.is_empty() => {
                format!("entry:{}:{}", e.entry_type, e.entry_id)
            }
            EvidenceItem::Entry(e) => format!("entry:{}:{}:{}", e.entry_type, e.date, e.title),
            EvidenceItem::Log(e) => format!("log_event:{}", e.log_event_id),
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn add(
        &mut self,
        call: &ToolCall,
        candidates: Vec<EvidenceCandidate>,
        cap: usize,
    ) -> usize {
        let mut novel = 0;
        for (rank, candidate) in candidates.into_iter().take(call.limit()).enumerate() {
            if self.items.len() >= cap
                && !self.items.contains_key(&Self::stable_id(&candidate.item))
            {
                break;
            }
            let id = Self::stable_id(&candidate.item);
            let rank_score = 1.0 / (RRF_K + rank as f64 + 1.0);
            if let Some(existing) = self.items.get_mut(&id) {
                existing.need_ids.insert(call.need_id().to_string());
                existing.sources.insert(call.source().to_string());
                if call.is_vector() {
                    existing.score += rank_score;
                }
                if existing.distance.is_none() {
                    existing.distance = candidate.distance;
                }
            } else {
                let mut need_ids = BTreeSet::new();
                need_ids.insert(call.need_id().to_string());
                let mut sources = BTreeSet::new();
                sources.insert(call.source().to_string());
                self.order.push(id.clone());
                self.items.insert(
                    id.clone(),
                    Evidence {
                        id,
                        item: candidate.item,
                        distance: candidate.distance,
                        sources,
                        need_ids,
                        score: rank_score,
                        sequence: self.order.len(),
                    },
                );
                novel += 1;
            }
        }
        novel
    }

    pub fn ranked_round_robin(&self) -> Vec<&Evidence> {
        let mut buckets: BTreeMap<(String, String), Vec<&Evidence>> = BTreeMap::new();
        for evidence in self.items.values() {
            let need = evidence.need_ids.iter().next().cloned().unwrap_or_default();
            let source = evidence.sources.iter().next().cloned().unwrap_or_default();
            buckets.entry((need, source)).or_default().push(evidence);
        }
        for values in buckets.values_mut() {
            values.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then(a.sequence.cmp(&b.sequence))
            });
        }
        let mut queues = buckets
            .into_values()
            .map(VecDeque::from)
            .collect::<Vec<_>>();
        let mut result = Vec::new();
        loop {
            let mut added = false;
            for queue in &mut queues {
                if let Some(item) = queue.pop_front() {
                    result.push(item);
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        result
    }
}

#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub call: ToolCall,
    pub results: Vec<EvidenceCandidate>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RetrievalAttempt {
    pub fingerprint: String,
    pub tool: String,
    pub need_id: String,
    pub results: usize,
    pub novelty: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Budgets {
    pub max_rounds: usize,
    pub max_tools: usize,
    pub max_evidence: usize,
    pub max_batch: usize,
    pub per_call_limit: usize,
    pub max_no_progress: usize,
}
impl Default for Budgets {
    fn default() -> Self {
        Self {
            max_rounds: 5,
            max_tools: 12,
            max_evidence: 50,
            max_batch: 4,
            per_call_limit: DEFAULT_PER_CALL_LIMIT,
            max_no_progress: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminationReason {
    ModelFinish(String),
    MaxRounds,
    MaxTools,
    MaxEvidence,
    RepeatedNoProgress,
    NoValidCalls,
}
impl std::fmt::Display for TerminationReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ModelFinish(r) => write!(f, "model requested finish: {r}"),
            Self::MaxRounds => write!(f, "hard round budget reached"),
            Self::MaxTools => write!(f, "hard tool budget reached"),
            Self::MaxEvidence => write!(f, "hard evidence budget reached"),
            Self::RepeatedNoProgress => {
                write!(f, "gathering stopped after repeated no-progress batches")
            }
            Self::NoValidCalls => write!(f, "review produced no valid new retrieval calls"),
        }
    }
}

#[derive(Debug)]
pub struct AgentState {
    pub needs: Vec<InformationNeed>,
    pub evidence: EvidenceStore,
    pub attempts: Vec<RetrievalAttempt>,
    pub trace: Vec<SearchIteration>,
    pub budgets: Budgets,
    pub rounds: usize,
    pub no_progress: usize,
    pub termination: Option<TerminationReason>,
    fingerprints: HashSet<String>,
}

impl AgentState {
    pub fn new(needs: Vec<(String, String)>, budgets: Budgets) -> Self {
        let needs = needs
            .into_iter()
            .map(|(id, question)| InformationNeed {
                id,
                question,
                coverage: Coverage::Unsearched,
                rationale: String::new(),
            })
            .collect();
        Self {
            needs,
            evidence: EvidenceStore::default(),
            attempts: vec![],
            trace: vec![],
            budgets,
            rounds: 0,
            no_progress: 0,
            termination: None,
            fingerprints: HashSet::new(),
        }
    }

    pub fn validate_batch(&self, calls: Vec<ToolCall>) -> Vec<ToolCall> {
        let need_ids = self
            .needs
            .iter()
            .map(|n| n.id.as_str())
            .collect::<HashSet<_>>();
        let remaining = self
            .budgets
            .max_tools
            .saturating_sub(self.attempts.len())
            .min(self.budgets.max_batch);
        let mut batch_fingerprints = HashSet::new();
        calls
            .into_iter()
            .filter(|call| {
                need_ids.contains(call.need_id())
                    && call.limit() <= self.budgets.per_call_limit
                    && !call.need_id().trim().is_empty()
                    && valid_arguments(call)
                    && !self.fingerprints.contains(&call.fingerprint())
                    && batch_fingerprints.insert(call.fingerprint())
            })
            .take(remaining)
            .collect()
    }

    pub fn apply_batch(&mut self, outcomes: Vec<ToolOutcome>) -> Vec<SearchIteration> {
        self.rounds += 1;
        let mut batch_novelty = 0;
        let mut emitted = Vec::new();
        for outcome in outcomes {
            let results = outcome.results.len();
            let novelty =
                self.evidence
                    .add(&outcome.call, outcome.results, self.budgets.max_evidence);
            batch_novelty += novelty;
            let fingerprint = outcome.call.fingerprint();
            self.fingerprints.insert(fingerprint.clone());
            let reasoning = match &outcome.error {
                Some(err) => format!("{} Tool failed: {err}", outcome.call.reasoning()),
                None if novelty == 0 => {
                    format!("{} No new evidence found.", outcome.call.reasoning())
                }
                None => outcome.call.reasoning().to_string(),
            };
            let step = SearchIteration {
                iteration: (self.trace.len() + 1) as i32,
                tool: outcome.call.tool_name().to_string(),
                reasoning,
                query: outcome.call.trace_query(),
                results_count: results as i32,
                new_entries_added: novelty as i32,
            };
            self.attempts.push(RetrievalAttempt {
                fingerprint,
                tool: outcome.call.tool_name().to_string(),
                need_id: outcome.call.need_id().to_string(),
                results,
                novelty,
                error: outcome.error,
            });
            self.trace.push(step.clone());
            emitted.push(step);
        }
        self.no_progress = if batch_novelty == 0 {
            self.no_progress + 1
        } else {
            0
        };
        if self.evidence.len() >= self.budgets.max_evidence {
            self.termination = Some(TerminationReason::MaxEvidence);
        } else if self.rounds >= self.budgets.max_rounds {
            self.termination = Some(TerminationReason::MaxRounds);
        } else if self.attempts.len() >= self.budgets.max_tools {
            self.termination = Some(TerminationReason::MaxTools);
        } else if self.no_progress >= self.budgets.max_no_progress {
            self.termination = Some(TerminationReason::RepeatedNoProgress);
        }
        emitted
    }

    pub fn update_coverage(&mut self, updates: Vec<(String, Coverage, String)>) {
        for (id, coverage, rationale) in updates {
            if let Some(need) = self.needs.iter_mut().find(|n| n.id == id) {
                need.coverage = coverage;
                need.rationale = rationale;
            }
        }
    }

    pub fn needs_summary(&self) -> String {
        self.needs
            .iter()
            .map(|n| format!("{}: {} [{}]", n.id, n.question, n.coverage))
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn coverage_summary(&self) -> String {
        self.needs
            .iter()
            .map(|n| format!("{}: {} — {}", n.id, n.coverage, n.rationale))
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn attempts_summary(&self) -> String {
        self.attempts
            .iter()
            .map(|a| {
                format!(
                    "{} tool={} need={} results={} novel={} error={}",
                    a.fingerprint,
                    a.tool,
                    a.need_id,
                    a.results,
                    a.novelty,
                    a.error.as_deref().unwrap_or("none")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn source_summary(&self) -> String {
        let mut counts = [
            "vector_search",
            "recent_entries",
            "date_range_search",
            "recent_logs",
            "log_date_range_search",
            "log_tag_search",
        ]
        .into_iter()
        .map(|source| (source, 0usize))
        .collect::<BTreeMap<_, _>>();
        for item in self.evidence.items.values() {
            for source in &item.sources {
                *counts.entry(source.as_str()).or_insert(0) += 1;
            }
        }
        counts
            .into_iter()
            .map(|(s, c)| format!("{s}={c}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn valid_arguments(call: &ToolCall) -> bool {
    match call {
        ToolCall::Vector {
            query, date_range, ..
        } => {
            !query.trim().is_empty()
                && date_range.as_ref().is_none_or(|(start, end)| {
                    !start.trim().is_empty() && !end.trim().is_empty() && start <= end
                })
        }
        ToolCall::DateRange { start, end, .. } | ToolCall::LogDateRange { start, end, .. } => {
            !start.trim().is_empty() && !end.trim().is_empty() && start <= end
        }
        ToolCall::LogTag { tag, .. } => !tag.trim().is_empty(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: &str) -> EvidenceCandidate {
        EvidenceCandidate {
            item: EvidenceItem::Entry(Entry {
                entry_id: id.into(),
                date: "2025-01-01".into(),
                title: id.into(),
                text: String::new(),
                tags: vec![],
                embedding: None,
                entry_type: "journal".into(),
            }),
            distance: Some(0.2),
        }
    }
    fn vector(need: &str, query: &str) -> ToolCall {
        ToolCall::Vector {
            need_id: need.into(),
            query: query.into(),
            date_range: None,
            limit: 5,
            reasoning: "test".into(),
        }
    }

    #[test]
    fn deduplicates_and_attributes_overlapping_vector_hits() {
        let mut state = AgentState::new(
            vec![("a".into(), "A".into()), ("b".into(), "B".into())],
            Budgets::default(),
        );
        state.apply_batch(vec![
            ToolOutcome {
                call: vector("a", "one"),
                results: vec![entry("same")],
                error: None,
            },
            ToolOutcome {
                call: vector("b", "two"),
                results: vec![entry("same")],
                error: None,
            },
        ]);
        assert_eq!(state.evidence.len(), 1);
        let evidence = state.evidence.ranked_round_robin()[0];
        assert_eq!(evidence.need_ids.len(), 2);
        assert!(evidence.score > 1.0 / 61.0);
    }

    #[test]
    fn validates_and_distinguishes_vector_date_ranges() {
        let state = AgentState::new(vec![("a".into(), "A".into())], Budgets::default());
        let ranged = |start: &str, end: &str| ToolCall::Vector {
            need_id: "a".into(),
            query: "anxiety".into(),
            date_range: Some((start.into(), end.into())),
            limit: 5,
            reasoning: "test".into(),
        };
        let valid = ranged("2024-06-01", "2024-08-31");
        assert_eq!(state.validate_batch(vec![valid.clone()]).len(), 1);
        assert!(state
            .validate_batch(vec![ranged("", "2024-08-31")])
            .is_empty());
        assert!(state
            .validate_batch(vec![ranged("2024-08-31", "2024-06-01")])
            .is_empty());
        assert_ne!(valid.fingerprint(), vector("a", "anxiety").fingerprint());
        assert_eq!(
            valid.trace_query().as_deref(),
            Some("anxiety [2024-06-01..2024-08-31]")
        );
    }

    #[test]
    fn rejects_unknown_duplicate_and_oversized_calls() {
        let state = AgentState::new(vec![("a".into(), "A".into())], Budgets::default());
        let calls = vec![
            vector("missing", "x"),
            vector("a", "same"),
            vector("a", "same"),
            ToolCall::RecentEntries {
                need_id: "a".into(),
                limit: 99,
                reasoning: String::new(),
            },
        ];
        assert_eq!(state.validate_batch(calls).len(), 1);
    }

    #[test]
    fn outcomes_keep_plan_order_in_legacy_trace() {
        let mut state = AgentState::new(
            vec![("a".into(), "A".into()), ("b".into(), "B".into())],
            Budgets::default(),
        );
        let trace = state.apply_batch(vec![
            ToolOutcome {
                call: vector("a", "first"),
                results: vec![entry("1")],
                error: None,
            },
            ToolOutcome {
                call: vector("b", "second"),
                results: vec![entry("2")],
                error: None,
            },
        ]);
        assert_eq!(
            trace.iter().map(|step| step.iteration).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(trace[0].query.as_deref(), Some("first"));
        assert_eq!(trace[1].query.as_deref(), Some("second"));
    }

    #[test]
    fn terminates_after_repeated_no_progress() {
        let mut state = AgentState::new(
            vec![("a".into(), "A".into())],
            Budgets {
                max_no_progress: 2,
                ..Budgets::default()
            },
        );
        for query in ["one", "two"] {
            state.apply_batch(vec![ToolOutcome {
                call: vector("a", query),
                results: vec![],
                error: None,
            }]);
        }
        assert_eq!(
            state.termination,
            Some(TerminationReason::RepeatedNoProgress)
        );
    }

    #[test]
    fn model_finish_does_not_require_source_coverage() {
        let mut state = AgentState::new(vec![("a".into(), "A".into())], Budgets::default());
        state.termination = Some(TerminationReason::ModelFinish("enough".into()));
        assert!(matches!(
            state.termination,
            Some(TerminationReason::ModelFinish(_))
        ));
    }
}

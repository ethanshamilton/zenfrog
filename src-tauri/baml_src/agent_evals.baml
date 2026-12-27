test AtomicDecomposition {
  functions [AgentPlanner]
  args {
    user_query "Compare my sleep and work stress lately"
    current_date "2025-02-15"
    max_calls 4
    per_call_limit 5
  }
  @@check(atomic_needs, {{ this.needs|length >= 2 }})
  @@check(has_retrieval, {{ this.calls|length >= 2 }})
}

test MixedSourcePlanning {
  functions [AgentPlanner]
  args {
    user_query "What have my journal reflections and quick logs said about exercise lately?"
    current_date "2025-02-15"
    max_calls 4
    per_call_limit 5
  }
  @@check(mixed_plan, {{ this.calls|length >= 2 }})
}

test GapDrivenReplanning {
  functions [AgentReviewer]
  args {
    user_query "Compare sleep and stress"
    current_date "2025-02-15"
    needs "sleep: sleep pattern; stress: work stress pattern"
    evidence_summary "sleep has two relevant entries; stress has none"
    attempts "VECTOR sleep pattern"
    source_summary "journal_entries=2 logs=0"
    max_calls 3
    per_call_limit 5
  }
  @@check(assesses_all_needs, {{ this.coverage|length == 2 }})
}

test NonPrematureCompletion {
  functions [AgentReviewer]
  args {
    user_query "Compare sleep and stress"
    current_date "2025-02-15"
    needs "sleep: sleep pattern; stress: work stress pattern"
    evidence_summary "sleep has evidence; stress is unsearched"
    attempts "VECTOR sleep pattern"
    source_summary "journal_entries=2 logs=0"
    max_calls 3
    per_call_limit 5
  }
  @@check(assesses_all_needs, {{ this.coverage|length == 2 }})
}

test RecentEntriesUseRecencySearch {
  functions [AgentPlanner]
  args {
    user_query "Summarize my most recent journal entries"
    current_date "2025-02-15"
    max_calls 4
    per_call_limit 5
  }
  @@check(one_need, {{ this.needs|length == 1 }})
  @@check(recent_not_vector, {{ this.calls[0].tool == "RECENT_ENTRIES" }})
}

test TimeBoundedSemanticRetrieval {
  functions [AgentPlanner]
  args {
    user_query "What was I anxious about last summer?"
    current_date "2025-02-15"
    max_calls 4
    per_call_limit 5
  }
  @@check(one_need, {{ this.needs|length == 1 }})
  @@check(filtered_vector, {{ this.calls[0].date_range.start_date == "2024-06-01" and this.calls[0].date_range.end_date == "2024-08-31" }})
}

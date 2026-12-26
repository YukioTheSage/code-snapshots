//! Search in snapshots. The extension can add an AI model and more detail; without
//! it this program searches by itself.

use super::batch::{self, Batch};
use crate::cli::ask::{Ask, Field, Part, Source, run};
use crate::cli::call::{Call, Reply, split_list};
use crate::cli::command::Command;
use anyhow::{Result, bail};

const RANKED_FIELDS: &[Field] = &[
    Field::whole("limit", "limit", "Limit results")
        .short("l")
        .default("20"),
    Field::number("threshold", "scoreThreshold", "Lowest score, from 0 to 1").short("t"),
    SNAPSHOTS,
    LANGUAGES,
    Field::text(
        "mode",
        "searchMode",
        "semantic, behavioral, pattern or hybrid",
    )
    .short("m")
    .default("semantic"),
    Field::unless(
        "no-explanations",
        "includeExplanations",
        "Leave out why something was found",
    ),
    NO_RELATIONSHIPS,
    Field::unless(
        "no-quality",
        "includeQualityMetrics",
        "Leave out quality metrics",
    ),
    CONTEXT.default("5"),
    Field::text(
        "ranking",
        "rankingStrategy",
        "relevance, quality, recency or usage",
    )
    .short("r")
    .default("relevance"),
    Field::whole(
        "max-per-file",
        "maxResultsPerFile",
        "Most results from one file",
    ),
    Field::unless(
        "no-diversify",
        "enableDiversification",
        "Do not spread results over files",
    ),
];

const BEHAVIOR_FIELDS: &[Field] = &[
    Field::whole("limit", "limit", "Limit results")
        .short("l")
        .default("20"),
    Field::number("threshold", "scoreThreshold", "Lowest score, from 0 to 1").short("t"),
    SNAPSHOTS,
    LANGUAGES,
    NO_RELATIONSHIPS,
    CONTEXT.default("5"),
];

const PATTERN_FIELDS: &[Field] = &[
    Field::whole("limit", "limit", "Limit results")
        .short("l")
        .default("15"),
    Field::number("threshold", "scoreThreshold", "Lowest score, from 0 to 1").short("t"),
    SNAPSHOTS,
    LANGUAGES,
    CONTEXT.default("8"),
];

const CRITERIA_FIELDS: &[Field] = &[
    Field::low(
        "complexity-min",
        "filterCriteria.complexityRange",
        "Lowest complexity",
    ),
    Field::high(
        "complexity-max",
        "filterCriteria.complexityRange",
        "Highest complexity",
    ),
    Field::number(
        "quality-min",
        "filterCriteria.qualityThreshold",
        "Lowest quality",
    ),
    Field::list(
        "semantic-types",
        "filterCriteria.semanticTypes",
        "Only these kinds of code, such as function,class",
    ),
    Field::list(
        "patterns",
        "filterCriteria.designPatterns",
        "Only with these design patterns",
    ),
    Field::list(
        "exclude-smells",
        "filterCriteria.excludeCodeSmells",
        "Not with these code smells",
    ),
    Field::list(
        "domains",
        "filterCriteria.businessDomains",
        "Only from these business domains",
    ),
];

const SNAPSHOTS: Field = Field::list(
    "snapshots",
    "snapshotIds",
    "Only these comma-separated snapshot ids",
);
const LANGUAGES: Field = Field::list(
    "languages",
    "languages",
    "Only these comma-separated languages",
);
const NO_RELATIONSHIPS: Field = Field::unless(
    "no-relationships",
    "includeRelationships",
    "Leave out related code",
);
const CONTEXT: Field =
    Field::whole("context", "contextRadius", "Lines to show around a result").short("c");

const METADATA: Part = Part("metadata", Source::AnswerOr("metadata", "{}"));
const SUGGESTIONS: Part = Part("suggestions", Source::AnswerOr("suggestions", "[]"));
const RELATED_QUERIES: Part = Part("relatedQueries", Source::AnswerOr("relatedQueries", "[]"));
const RESULTS: Part = Part("results", Source::AnswerOrAll("results"));
const ALL_RESULTS: Part = Part("results", Source::All);

const BY_MEANING: Ask = Ask {
    method: "enhancedSearch",
    fixed: r#"{"filterCriteria":{}}"#,
    arg: "query",
    fields: &[RANKED_FIELDS, CRITERIA_FIELDS],
    ..Ask::NOTHING
};

const BEHAVIORAL_MODE: Part = Part("searchMode", Source::Fixed(r#""behavioral""#));
const MATCHED_BEHAVIORS: Part = Part(
    "behaviorAnalysis.matchedBehaviors",
    Source::Each("results", "explanation.matchedConcepts"),
);
const CONFIDENCE_SCORES: Part = Part(
    "behaviorAnalysis.confidenceScores",
    Source::Each("results", "explanation.confidenceFactors"),
);
const BEHAVIOR_ADVICE: &[&str] = &[
    "Describe the behavior in another way",
    "Check which snapshots there are",
];

const PATTERN_MODE: Part = Part("searchMode", Source::Fixed(r#""pattern""#));
const FOUND_PATTERNS: Part = Part(
    "patternAnalysis.foundPatterns",
    Source::Each("results", "enhancedMetadata.designPatterns"),
);
const IMPLEMENTATIONS: Part = Part("patternAnalysis.implementations", Source::Count("results"));
const QUALITY_SCORES: Part = Part(
    "patternAnalysis.qualityScores",
    Source::Each("results", "qualityMetrics.overallScore"),
);
const PATTERN_ADVICE: &[&str] = &[
    "Check the spelling of the pattern",
    "Try a common one, such as Factory, Observer or Strategy",
];

pub static COMMANDS: &[Command] = &[
    Command::new("search query", "<query>", "Search the code of all snapshots", run)
        .alias("q")
        .ask(&Ask {
            reply: &[
                Part("query", Source::Arg),
                RESULTS,
                METADATA,
                SUGGESTIONS,
                RELATED_QUERIES,
                Part("enhanced", Source::Fixed("true")),
            ],
            ..BY_MEANING
        })
        .suggestions(&[
            "Check the options",
            "Check which snapshots there are",
            "Try simpler words",
        ]),
    Command::new("search behavioral", "<description>", "Search by what code does", run)
        .ask(&Ask {
            method: "enhancedSearch",
            fixed: r#"{"searchMode":"behavioral","includeExplanations":true,"filterCriteria":{}}"#,
            arg: "query",
            fields: &[BEHAVIOR_FIELDS, CRITERIA_FIELDS],
            reply: &[
                Part("description", Source::Arg),
                BEHAVIORAL_MODE,
                RESULTS,
                METADATA,
                MATCHED_BEHAVIORS,
                CONFIDENCE_SCORES,
            ],
            ..Ask::NOTHING
        })
        .suggestions(BEHAVIOR_ADVICE),
    Command::new("search pattern", "<pattern-type>", "Search for a design pattern", run)
        .alias("p")
        .ask(&Ask {
            method: "enhancedSearch",
            fixed: r#"{"searchMode":"pattern","includeExplanations":true,"includeRelationships":true,"filterCriteria":{}}"#,
            arg: "patternType",
            fields: &[PATTERN_FIELDS, CRITERIA_FIELDS],
            reply: &[
                Part("patternType", Source::Arg),
                PATTERN_MODE,
                RESULTS,
                METADATA,
                FOUND_PATTERNS,
                IMPLEMENTATIONS,
                QUALITY_SCORES,
            ],
            ..Ask::NOTHING
        })
        .suggestions(PATTERN_ADVICE),
    Command::new("search batch", "<queries-file>", "Run several searches from a JSON file", run_batch)
        .alias("b")
        .options(&batch::options("3"))
        .suggestions(batch::ADVICE),
    Command::new("search index", "", "Prepare snapshots for search", run_index).ask(&Ask {
        method: "indexSnapshots",
        fields: &[&[
            Field::flag("all", "", "Every snapshot (the default)"),
            SNAPSHOTS,
            Field::flag("force", "force", "Has no effect any more"),
            Field::flag("purge", "purgeFirst", "Has no effect any more"),
        ]],
        reply: &[
            Part("indexing", Source::All),
            Part("message", Source::Fixed(r#""Snapshots are ready for search""#)),
        ],
        ..Ask::NOTHING
    }),
];

/// The same searches, whose answers hold everything the extension said.
pub static DETAILED_COMMANDS: &[Command] = &[
    Command::new(
        "search-enhanced query",
        "<query>",
        "Search the code of all snapshots",
        run,
    )
    .alias("q")
    .ask(&Ask {
        reply: &[
            Part("query", Source::Arg),
            ALL_RESULTS,
            METADATA,
            SUGGESTIONS,
            RELATED_QUERIES,
        ],
        ..BY_MEANING
    })
    .suggestions(&["Check the options", "Check which snapshots there are"]),
    Command::new(
        "search-enhanced behavioral",
        "<description>",
        "Search by what code does",
        run,
    )
    .ask(&Ask {
        method: "enhancedSearch",
        fixed: r#"{"searchMode":"behavioral","includeExplanations":true}"#,
        arg: "query",
        fields: &[BEHAVIOR_FIELDS],
        reply: &[
            Part("description", Source::Arg),
            BEHAVIORAL_MODE,
            ALL_RESULTS,
            METADATA,
            MATCHED_BEHAVIORS,
            CONFIDENCE_SCORES,
        ],
        ..Ask::NOTHING
    })
    .suggestions(BEHAVIOR_ADVICE),
    Command::new(
        "search-enhanced pattern",
        "<pattern-type>",
        "Search for a design pattern",
        run,
    )
    .alias("p")
    .ask(&Ask {
        method: "enhancedSearch",
        fixed: r#"{"searchMode":"pattern","includeExplanations":true,"includeRelationships":true}"#,
        arg: "patternType",
        fields: &[PATTERN_FIELDS],
        reply: &[
            Part("patternType", Source::Arg),
            PATTERN_MODE,
            ALL_RESULTS,
            METADATA,
            FOUND_PATTERNS,
            IMPLEMENTATIONS,
            QUALITY_SCORES,
        ],
        ..Ask::NOTHING
    })
    .suggestions(PATTERN_ADVICE),
    Command::new(
        "search-enhanced batch",
        "<queries-file>",
        "Run several searches from a JSON file",
        run_batch,
    )
    .alias("b")
    .options(&batch::options("3"))
    .suggestions(batch::ADVICE),
];

fn run_index(call: &Call) -> Result<Reply> {
    if call.has("all") && call.has("snapshots") {
        bail!("Pass either --all or --snapshots, not both.");
    }
    if call
        .text("snapshots")
        .is_some_and(|text| split_list(text).is_empty())
    {
        bail!("Pass at least one id with --snapshots, or omit it to index every snapshot.");
    }
    run(call)
}

static BATCH: Batch = Batch {
    method: "batchSearch",
    list: "queries",
    id: "query",
    defaults: r#"{"searchMode":"semantic","limit":20,"includeExplanations":true,"includeRelationships":true,"contextRadius":5,"filterCriteria":{}}"#,
    counts: &[
        "totalQueries",
        "successfulQueries",
        "failedQueries",
        "averageResponseTime",
    ],
    concurrency: 3,
    otherwise: Some("enhancedSearch"),
};

fn run_batch(call: &Call) -> Result<Reply> {
    BATCH.run(call)
}

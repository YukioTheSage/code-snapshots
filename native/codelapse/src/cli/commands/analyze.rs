//! Analyse code, which needs VS Code.

use super::batch::{self, Batch};
use crate::cli::ask::{Ask, Field, Part, Source, run};
use crate::cli::call::{Call, Reply};
use crate::cli::command::Command;
use anyhow::Result;

/// These are for other commands about chunks too.
pub const SNAPSHOT: &[Field] = &[Field::text("snapshot", "snapshotId", "Snapshot id").short("s")];
pub const INCLUDED: &[Field] = &[
    Field::unless(
        "no-relationships",
        "includeRelationships",
        "Leave out related code",
    ),
    Field::unless("no-quality", "includeQuality", "Leave out quality metrics"),
    Field::unless("no-context", "includeContext", "Leave out the surroundings"),
];
pub const LINKS: &[Field] = &[
    Field::unless("no-transitive", "includeTransitive", "Only direct ones"),
    Field::whole("depth", "maxDepth", "How far to follow them")
        .short("d")
        .default("3"),
    Field::unless(
        "no-strength",
        "includeStrength",
        "Do not work out how strong they are",
    ),
];

const TYPE: &[Field] = &[
    Field::text("type", "analysisType", "full, quick or quality")
        .short("t")
        .default("full"),
];

pub static COMMANDS: &[Command] = &[
    Command::new(
        "analyze chunk",
        "<chunk-id>",
        "Analyse a chunk of code",
        run,
    )
    .ask(&Ask {
        method: "analyzeChunk",
        arg: "chunkId",
        fields: &[SNAPSHOT, TYPE, INCLUDED],
        reply: &[
            Part("chunkId", Source::Arg),
            Part("analysis", Source::All),
            Part(
                "summary.qualityScore",
                Source::AnswerOr("analysis.qualityMetrics.overallScore", "0"),
            ),
            Part(
                "summary.complexityScore",
                Source::AnswerOr("analysis.qualityMetrics.complexityScore", "0"),
            ),
            Part(
                "summary.relationshipCount",
                Source::Count("analysis.relationships"),
            ),
            Part(
                "summary.securityConcerns",
                Source::Count("analysis.securityConcerns"),
            ),
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check the chunk id", "Check which snapshots there are"]),
    Command::new(
        "analyze file",
        "<file-path>",
        "Analyse a file in a snapshot",
        run,
    )
    .ask(&Ask {
        method: "analyzeFile",
        arg: "filePath",
        needs_snapshot: "file analysis",
        fields: &[
            SNAPSHOT,
            TYPE,
            &[
                Field::unless("no-chunks", "includeChunks", "Leave out its chunks"),
                Field::unless("no-metrics", "includeMetrics", "Leave out metrics"),
                Field::unless(
                    "no-suggestions",
                    "includeSuggestions",
                    "Leave out suggestions",
                ),
            ],
        ],
        reply: &[
            Part("filePath", Source::Sent("filePath")),
            Part("snapshotId", Source::Sent("snapshotId")),
            Part("analysis", Source::All),
            Part(
                "summary.totalChunks",
                Source::AnswerOr("fileMetrics.totalChunks", "0"),
            ),
            Part(
                "summary.totalLines",
                Source::AnswerOr("fileMetrics.totalLines", "0"),
            ),
            Part(
                "summary.averageQuality",
                Source::AnswerOr("fileMetrics.averageQuality", "0"),
            ),
            Part(
                "summary.securityConcerns",
                Source::Count("fileMetrics.securityConcerns"),
            ),
            Part(
                "summary.designPatterns",
                Source::Count("fileMetrics.designPatterns"),
            ),
        ],
        ..Ask::NOTHING
    })
    .suggestions(&[
        "Check the path of the file",
        "Check which snapshots there are",
    ]),
    Command::new(
        "analyze quality",
        "<target>",
        "Measure the quality of code",
        run,
    )
    .ask(&Ask {
        method: "analyzeQuality",
        fixed: r#"{"metrics":["all"]}"#,
        arg: "target",
        needs_snapshot: "quality analysis",
        fields: &[
            SNAPSHOT,
            &[
                Field::list("metrics", "metrics", "Only these comma-separated metrics").short("m"),
                Field::unless(
                    "no-recommendations",
                    "includeRecommendations",
                    "Leave out recommendations",
                ),
                Field::unless("no-trends", "includeTrends", "Leave out trends"),
                Field::number("threshold", "threshold", "Lowest quality, from 0 to 1")
                    .default("0.7"),
            ],
        ],
        reply: &[
            Part("target", Source::Arg),
            Part("snapshotId", Source::Sent("snapshotId")),
            Part("qualityAnalysis", Source::Answer("qualityAnalysis")),
            Part(
                "summary.overallScore",
                Source::AnswerOr("qualityAnalysis.overallScore", "0"),
            ),
            Part(
                "summary.improvingMetrics",
                Source::Count("qualityAnalysis.trends.improving"),
            ),
            Part(
                "summary.decliningMetrics",
                Source::Count("qualityAnalysis.trends.declining"),
            ),
            Part(
                "summary.recommendations",
                Source::Count("qualityAnalysis.recommendations"),
            ),
        ],
    })
    .suggestions(&["Check the target", "Check which snapshots there are"]),
    Command::new(
        "analyze relationships",
        "<chunk-id>",
        "Show what a chunk depends on and what depends on it",
        run,
    )
    .ask(&Ask {
        method: "getChunkDependencies",
        arg: "chunkId",
        fields: &[
            LINKS,
            &[Field::list(
                "types",
                "relationshipTypes",
                "Only these comma-separated kinds",
            )],
        ],
        reply: &[
            Part("chunkId", Source::Arg),
            Part("relationships", Source::All),
            Part(
                "summary.directDependencies",
                Source::Count("dependencies.direct"),
            ),
            Part(
                "summary.transitiveDependencies",
                Source::Count("dependencies.transitive"),
            ),
            Part("summary.dependents", Source::Count("dependents")),
            Part("summary.strongestRelationship", Source::Strongest),
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check the chunk id", "Check the depth"]),
    Command::new(
        "analyze batch",
        "<input-file>",
        "Run several analyses from a JSON file",
        run_batch,
    )
    .options(&batch::options("5"))
    .suggestions(batch::ADVICE),
];

static BATCH: Batch = Batch {
    method: "batchAnalyze",
    list: "operations",
    id: "op",
    defaults: "{}",
    counts: &[
        "totalOperations",
        "successfulOperations",
        "failedOperations",
        "metadata.processingTime",
    ],
    concurrency: 5,
    otherwise: None,
};

fn run_batch(call: &Call) -> Result<Reply> {
    BATCH.run(call)
}

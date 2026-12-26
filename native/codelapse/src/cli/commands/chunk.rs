//! Split code into parts, which needs VS Code.

use super::analyze::{INCLUDED, LINKS, SNAPSHOT};
use crate::cli::ask::{Ask, Field, Part, Source, run};
use crate::cli::command::Command;

const CHUNKING: &[Field] = &[
    Field::text(
        "strategy",
        "strategy",
        "semantic, syntactic, fixed or adaptive",
    )
    .default("semantic"),
    Field::whole("max-size", "options.maxChunkSize", "Most lines in a chunk").default("1000"),
    Field::whole(
        "min-size",
        "options.minChunkSize",
        "Fewest lines in a chunk",
    )
    .default("50"),
    Field::whole("overlap", "options.overlap", "Lines two chunks share").default("0"),
    Field::unless(
        "no-preserve-structure",
        "options.preserveStructure",
        "Cut through functions if needed",
    ),
    Field::unless(
        "no-context",
        "options.includeContext",
        "Leave out the surroundings",
    ),
];

const CHUNK_ID: Part = Part("chunkId", Source::Arg);
const SNAPSHOT_ID: Part = Part("snapshotId", Source::Arg);
const STRATEGY: Part = Part("strategy", Source::Sent("strategy"));
const SUMMARY: Part = Part("summary", Source::Answer("summary"));
const METADATA: Part = Part("metadata", Source::Answer("metadata"));

pub static COMMANDS: &[Command] = &[
    Command::new(
        "chunk file",
        "<file-path>",
        "Split a file of a snapshot into chunks",
        run,
    )
    .ask(&Ask {
        method: "enhancedChunkFile",
        arg: "filePath",
        needs_snapshot: "file chunking",
        fields: &[SNAPSHOT, CHUNKING],
        reply: &[
            Part("filePath", Source::Arg),
            Part("snapshotId", Source::Sent("snapshotId")),
            STRATEGY,
            Part("chunks", Source::Answer("chunks")),
            SUMMARY,
            METADATA,
        ],
        ..Ask::NOTHING
    })
    .suggestions(&[
        "Check the path of the file",
        "Check which snapshots there are",
    ]),
    Command::new(
        "chunk snapshot",
        "<snapshot-id>",
        "Split a whole snapshot into chunks",
        run,
    )
    .ask(&Ask {
        method: "chunkSnapshot",
        arg: "snapshotId",
        fields: &[
            CHUNKING,
            &[
                Field::list(
                    "patterns",
                    "filePatterns",
                    "Only files that match these comma-separated patterns",
                ),
                Field::unless(
                    "no-exclude-binary",
                    "options.excludeBinary",
                    "Also binary files",
                ),
                Field::flag("exclude-tests", "options.excludeTests", "Leave out tests"),
            ],
        ],
        reply: &[
            SNAPSHOT_ID,
            STRATEGY,
            Part("results", Source::Answer("results")),
            SUMMARY,
            METADATA,
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check which snapshots there are", "Check the patterns"]),
    Command::new(
        "chunk list",
        "<snapshot-id>",
        "List the chunks of a snapshot",
        run,
    )
    .ask(&Ask {
        method: "listChunks",
        fixed: r#"{"filters":{}}"#,
        arg: "snapshotId",
        fields: &[&[
            Field::text("file", "filePath", "Only from this file").short("f"),
            Field::list("types", "filters.semanticTypes", "Only these kinds of code"),
            Field::number("quality-min", "filters.qualityThreshold", "Lowest quality"),
            Field::low(
                "complexity-min",
                "filters.complexityRange",
                "Lowest complexity",
            ),
            Field::high(
                "complexity-max",
                "filters.complexityRange",
                "Highest complexity",
            ),
            Field::list(
                "patterns",
                "filters.hasPatterns",
                "Only with these design patterns",
            ),
            Field::list(
                "exclude-smells",
                "filters.excludeSmells",
                "Not with these code smells",
            ),
            Field::whole("page", "pagination.page", "Page number")
                .short("p")
                .default("1"),
            Field::whole("limit", "pagination.limit", "Results on a page")
                .short("l")
                .default("50"),
            Field::text("sort", "sortBy", "startLine, quality, complexity or type")
                .default("startLine"),
            Field::text("order", "sortOrder", "asc or desc").default("asc"),
        ]],
        reply: &[
            SNAPSHOT_ID,
            Part("chunks", Source::Answer("chunks")),
            Part("pagination", Source::Answer("pagination")),
            Part("filters", Source::Sent("filters")),
            METADATA,
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check which snapshots there are", "Check the filters"]),
    Command::new(
        "chunk metadata",
        "<chunk-id>",
        "Show the details of a chunk",
        run,
    )
    .ask(&Ask {
        method: "getChunkMetadata",
        arg: "chunkId",
        fields: &[
            INCLUDED,
            &[
                Field::whole("context-radius", "contextRadius", "Lines to show around it")
                    .default("5"),
            ],
        ],
        reply: &[
            CHUNK_ID,
            METADATA,
            Part("relationships", Source::Answer("relationships")),
            Part("qualityMetrics", Source::Answer("qualityMetrics")),
            Part("responseMetadata", Source::Answer("responseMetadata")),
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check the chunk id"]),
    Command::new(
        "chunk context",
        "<chunk-id>",
        "Show what is around a chunk",
        run,
    )
    .ask(&Ask {
        method: "getChunkContext",
        arg: "chunkId",
        fields: &[&[
            Field::whole("radius", "contextRadius", "Lines to show around it")
                .short("r")
                .default("5"),
            Field::unless(
                "no-file-context",
                "includeFileContext",
                "Leave out the file",
            ),
            Field::unless(
                "no-architectural",
                "includeArchitecturalContext",
                "Leave out the architecture",
            ),
            Field::unless(
                "no-business",
                "includeBusinessContext",
                "Leave out the business side",
            ),
        ]],
        reply: &[
            CHUNK_ID,
            Part("context", Source::Answer("context")),
            METADATA,
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check the chunk id"]),
    Command::new(
        "chunk dependencies",
        "<chunk-id>",
        "Show what a chunk depends on",
        run,
    )
    .ask(&Ask {
        method: "getChunkDependencies",
        arg: "chunkId",
        fields: &[
            LINKS,
            &[Field::list(
                "types",
                "dependencyTypes",
                "Only these comma-separated kinds",
            )],
        ],
        reply: &[
            CHUNK_ID,
            Part("dependencies", Source::Answer("dependencies")),
            Part("dependents", Source::Answer("dependents")),
            METADATA,
            Part(
                "summary.directDependencies",
                Source::Count("dependencies.direct"),
            ),
            Part(
                "summary.transitiveDependencies",
                Source::Count("dependencies.transitive"),
            ),
            Part("summary.totalDependents", Source::Count("dependents")),
        ],
        ..Ask::NOTHING
    })
    .suggestions(&["Check the chunk id", "Check the depth"]),
];

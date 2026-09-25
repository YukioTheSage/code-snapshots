# Documentation validation checklist

Use this checklist for each documentation change. Check an item only after verifying it for the files in that change. Empty boxes are not a project-wide failure or a claim about older documents.

## Style guide compliance

### Heading hierarchy
- [ ] All documents use only one H1 heading
- [ ] Headings follow proper hierarchy (H1 → H2 → H3 → H4)
- [ ] Headings use sentence case (not title case)
- [ ] Headings are descriptive and specific

### Code examples
- [ ] All code blocks specify language for syntax highlighting
- [ ] Commands use consistent formatting
- [ ] JSON examples are complete and realistic
- [ ] Inline code uses backticks for commands, file names, and code elements

### Cross-references
- [ ] Internal links use relative paths
- [ ] External links use descriptive text
- [ ] Navigation aids are provided for long documents

### Callouts and warnings
- [ ] Warnings use consistent icons and formatting
- [ ] Experimental feature warnings are properly formatted
- [ ] Security warnings are prominently displayed

### Lists and tables
- [ ] Unordered lists use consistent bullet formatting
- [ ] Ordered lists use numbers for sequential steps
- [ ] Tables are properly formatted with headers

### File paths and commands
- [ ] File paths use consistent formatting
- [ ] Commands are formatted with proper syntax highlighting
- [ ] Keyboard shortcuts are formatted consistently

## Content validation

### Technical accuracy
- [ ] All command examples are tested and working
- [ ] Configuration settings are current and accurate
- [ ] API references match actual implementation
- [ ] Version numbers are up to date

### Consistency
- [ ] Terminology is used consistently across documents
- [ ] Feature names are standardized
- [ ] Cross-references are accurate and working

### Completeness
- [ ] All features are documented
- [ ] Common use cases are covered
- [ ] Troubleshooting guides are comprehensive
- [ ] Examples cover basic and advanced usage

## Template validation

### Documentation templates
- [ ] API documentation template follows style guide
- [ ] Feature documentation template is consistent
- [ ] Troubleshooting entry template is standardized
- [ ] Templates include all required sections

### Template usage
- [ ] New documentation uses approved templates
- [ ] Existing documentation follows template structure
- [ ] Templates are updated when style guide changes

## Quality assurance

### Readability
- [ ] Language is clear and concise
- [ ] Technical terms are defined on first use
- [ ] Content is organized logically
- [ ] Examples are practical and relevant

### Accessibility
- [ ] Headings provide proper document structure
- [ ] Links have descriptive text
- [ ] Code examples are properly formatted
- [ ] Content is scannable with clear sections

### Maintenance
- [ ] Documentation is up to date with latest features
- [ ] Deprecated features are removed or marked
- [ ] Links are tested and working
- [ ] Examples are verified to work

## Final review checklist

Before publishing or updating documentation:

- [ ] Document follows standard structure from style guide
- [ ] All headings use sentence case and proper hierarchy
- [ ] Code blocks specify language for syntax highlighting
- [ ] Commands and examples are tested and working
- [ ] Cross-references use relative paths and work correctly
- [ ] Callouts use appropriate icons and formatting
- [ ] Tables and lists are properly formatted
- [ ] Technical terms are consistent across documents
- [ ] Content is proofread for grammar and spelling
- [ ] Links are tested and functional

---

Record the commands or manual checks used to validate examples and links in the pull request. Run `git diff --check` before submitting.

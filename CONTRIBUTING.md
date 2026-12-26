# Contributing to CodeLapse

Thank you for your interest in contributing to CodeLapse! We welcome contributions from the community and are excited to work with you.

## 🚀 Quick Start

1. **Fork the repository** on GitHub
2. **Clone your fork** locally: `git clone https://github.com/YOUR_USERNAME/code-snapshots.git`
3. **Install dependencies and build the program**:

   ```bash
   npm ci
   cargo build --release --manifest-path native/codelapse/Cargo.toml
   ```

4. **Open in VS Code** and press `F5` to launch the Extension Development Host
5. **Make your changes** and test them - see [Testing your changes](#testing-your-changes)
6. **Submit a pull request** with a clear description

## 📋 Development Setup

### Prerequisites

- **Node.js** 22 or higher (the npm package itself runs on 18.15.0)
- **[Rust](https://rustup.rs)** 1.95 or higher and a C compiler
- **VS Code** 1.85.0 or higher (the extension declares `engines.vscode ^1.85.0`)
- **npm** 9 or higher
- **Git**

### Installation

```bash
# Clone the repository
git clone https://github.com/YukioTheSage/code-snapshots.git
cd code-snapshots

# Install the extension dependencies
npm ci

# Build the program that the extension and the command line run
cargo build --release --manifest-path native/codelapse/Cargo.toml
```

### Building and testing

```bash
# Type checking
npm run check-types

# Build for development
npm run compile

# Build for production
npm run esbuild-prod

# Run linting
npm run lint

# Fix linting issues
npm run lint:fix

# Format code
npm run format
```

### Testing your changes

Extension unit tests:

```bash
npx jest --runInBand --forceExit
```

The program and the package that npm installs:

```bash
cd native/codelapse
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
node --test test/*.test.mjs
cd ../../cli && npm test
```

[native/codelapse/README.md](native/codelapse/README.md) also explains the crash
tests. After changing a command, run
`node cli/docs.mjs native/codelapse/target/release/codelapse` to renew its help
pages.

Lint budget - the warning ceiling may only fall, never rise:

```bash
npm run lint:budget
```

Formatting (TypeScript only; markdown is not checked):

```bash
npm run format:check
```

**Extension testing:** open the project in VS Code and press F5 to launch the
Extension Development Host, then exercise your change in the new window.

**CLI testing:** run `native/codelapse/target/release/codelapse` in any project folder.

## 🎯 How to Contribute

### Reporting bugs

Before creating bug reports, please check the [existing issues](https://github.com/YukioTheSage/code-snapshots/issues) to avoid duplicates.

**When filing a bug report, please include**:
- Clear, descriptive title
- Steps to reproduce the issue
- Expected vs actual behavior
- VS Code version and operating system
- Extension version
- Relevant logs (use `CodeLapse: Show Logs`)

### Suggesting features

We love feature suggestions! Please:
- Check existing [feature requests](https://github.com/YukioTheSage/code-snapshots/issues?q=is%3Aissue+is%3Aopen+label%3Aenhancement)
- Describe the problem you're trying to solve
- Explain your proposed solution
- Consider the impact on existing users

### Code contributions

#### Areas we need help with

- 🐛 **Bug fixes** - Check issues labeled `bug`
- ✨ **New features** - Check issues labeled `enhancement`
- 📚 **Documentation** - Always room for improvement
- 🧪 **Testing** - Help us improve test coverage
- 🎨 **UI/UX** - Make the extension more intuitive
- ⚡ **Performance** - Optimize snapshot operations

#### Coding guidelines

**TypeScript Style**:
- Use TypeScript for all new code
- Follow existing code style (we use Prettier)
- Add type annotations where helpful
- Use meaningful variable and function names

**Code Organization**:
- Keep functions focused and small
- Add JSDoc comments for public APIs
- Use consistent error handling patterns
- Follow the existing project structure

**Testing**:
- Add tests for new functionality
- Ensure existing tests pass
- Test edge cases and error conditions

#### Pull request process

1. **Create a feature branch**: `git checkout -b feature/your-feature-name`
2. **Make your changes** following our coding guidelines
3. **Test thoroughly** in the Extension Development Host
4. **Update documentation** if needed
5. **Run linting and formatting**: `npm run lint:fix && npm run format`
6. **Commit with clear messages** following [Conventional Commits](https://conventionalcommits.org/)
7. **Push to your fork**: `git push origin feature/your-feature-name`
8. **Create a pull request** with:
   - Clear title and description
   - Reference any related issues
   - Screenshots/GIFs for UI changes
   - Test instructions for reviewers

## 🏗️ Architecture Overview

### Extension structure

```text
src/
├── extension.ts          # Main extension entry point
├── commands/            # The commands, by what they are for
├── engine.ts           # Runs the program in native/codelapse
├── snapshotManager.ts   # Snapshots, asked of the program
├── services/           # Business logic services
├── ui/                # User interface components
├── types/             # TypeScript type definitions
└── utils/             # Utility functions
```

### Key components

- **engine.ts**: Starts the program and asks it things
- **SnapshotManager**: Snapshots as the extension sees them; the program does the work
- **UI Components**: Tree views, webviews, and user interactions
- **Commands**: VS Code command implementations
- **Services**: Semantic search, Git integration, auto-snapshot rules

### The program and the command line

```text
native/codelapse/  # The engine and all commands, in Rust. Has its own README
cli/               # The npm package codelapse-cli: starts the program, and the guides
native/vsix/       # Makes the extension's packages, with the program inside
```

## 🔒 Security Considerations

### Experimental features

When working with experimental features (like semantic search):
- Always include appropriate warnings in documentation
- Implement opt-in mechanisms for risky features
- Consider data privacy implications
- Test with non-sensitive code first

### API key handling

- Never commit API keys or secrets
- Use environment variables for configuration
- Provide clear security warnings to users
- Implement secure storage mechanisms

## 📝 Documentation Standards

- Update relevant documentation for any changes
- Use clear, concise language
- Include code examples where helpful
- Test all documented procedures
- Follow the established documentation style

## 🤝 Community Guidelines

### Code of conduct

We are committed to providing a welcoming and inclusive environment. Please:
- Be respectful and constructive in all interactions
- Focus on what's best for the community
- Show empathy towards other community members
- Accept constructive criticism gracefully

### Communication

- **GitHub Issues**: Bug reports, feature requests, questions
- **Pull Requests**: Code contributions and discussions
- **Discussions**: General questions and community chat

## 🏷️ Release Process

### Versioning

We follow [Semantic Versioning](https://semver.org/):
- **MAJOR**: Breaking changes
- **MINOR**: New features (backward compatible)
- **PATCH**: Bug fixes (backward compatible)

### Release checklist (maintainers)

Follow the [release guide](docs/RELEASING.md) for version alignment, package checks, publish order, tags, and post-publish verification across the core, CLI, and extension.

## 🙏 Recognition

Contributors are recognized in:
- GitHub contributors list
- Release notes for significant contributions
- Special thanks in documentation

## ❓ Questions?

- Check the [documentation](docs/)
- Read our [Troubleshooting Guide](docs/TROUBLESHOOTING.md)
- Search [existing issues](https://github.com/YukioTheSage/code-snapshots/issues)
- Use our [question template](.github/ISSUE_TEMPLATE/question.md) for support requests
- Join [GitHub Discussions](https://github.com/YukioTheSage/code-snapshots/discussions) for community chat

## 📋 Community Resources

- **[Code of Conduct](CODE_OF_CONDUCT.md)** - Our community standards
- **[Security Policy](SECURITY.md)** - How to report security issues
- **[Issue Templates](.github/ISSUE_TEMPLATE/)** - Structured issue reporting
- **[Maintainer Guide](.github/MAINTAINER_GUIDE.md)** - For project maintainers

Thank you for contributing to CodeLapse! 🎉

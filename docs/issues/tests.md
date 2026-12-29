# Tests as in PyCharm

Built: the tab "Tests" beside "Debugger" and "Console", Run and Debug above each test, and a debugger for Go. Checks of
a commit without a pull request were decided against on 2026-12-27.

**How results are read.** Of what each runner writes for machines, so nothing has to be installed in the project:

| Runner | Read from | Seen while it runs |
| --- | --- | --- |
| cargo test | its lines | yes |
| go test | `-json` | yes |
| unittest, Django | `-v` | yes |
| pytest, Vitest, node, Playwright | a JUnit report in a temporary folder | no |
| Jest | a JSON report | no |

**Limits**

- Gradle, Maven, PHPUnit, RSpec, Mocha and dotnet are left out until somebody needs them.
- Tests in JavaScript and Go are found by a pattern. A name that is put together while it runs has no button.
- Tests of a folder in a container run in its terminal only. Those on a server run there, also while nobody is connected.
- An agent runs tests with its shell. What it ran is not in the tab.

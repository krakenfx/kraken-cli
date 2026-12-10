# Pinned npm formatters

Two npm-owned formatters run against this tree. Each lives in its own profile
so a CI job installs one and nothing else, and each is pinned to an exact
version — `run-npm-tool.mjs` refuses to execute when the installed bytes differ
from the pin.

## Vetting

Recorded when a dependency is added or its pin moves, because the pin is what
CI executes.

| Package            | Version | Licence | Released     | Transitive | Audit                  |
| ------------------ | ------- | ------- | ------------ | ---------- | ---------------------- |
| `markdownlint-cli` | 0.50.0  | MIT     | 2026-10-24   | 75         | 5 advisories at 2026-11-09, none high |
| `prettier`         | 3.10.1  | MIT     | 2026-11-12   | 0          | clean at 2026-11-24    |

Both are actively maintained, MIT (compatible), and standard tooling with broad
adoption. `markdownlint-cli` brings 75 transitive packages, which is the whole
supply-chain cost of this directory; `prettier` vendors its dependencies and
brings none.

`markdownlint-cli` is pinned at 0.50.0 because it audits better than the pin it
replaced: 0.49.1 now reports 8 advisories, one of them high, and 0.50.0 reports
5, none high. The five are two advisories and the packages that depend on them.
`minimatch` has a denial of service through glob amplification
(GHSA-g3hv-75wg-m249, moderate). `katex` has a prototype-pollution trust bypass
(GHSA-238p-pmpm-9mq7, low), reached through `markdownlint` and
`micromark-extension-math`. No release clears either: npm's only offered fix is
a downgrade to 0.33.0. The tool only lints this repository's Markdown, so
neither advisory takes untrusted input here. Re-audit on the next pin move and
drop this paragraph once a release clears them.

## Re-auditing

Audit against the public registry explicitly:

```bash
npm audit --package-lock-only --registry https://registry.npmjs.org/
```

If your npm registry is a mirror, keep the flag: a mirror that cannot audit
packages it does not host reports one "Component not found [low]" per package
instead. That is not a vulnerability count, and reading it as one hides real
findings: four high-severity `js-yaml` and `smol-toml` advisories in
`markdownlint-cli` 0.49.0 were invisible until this flag was added.

## Changing a pin

1. Edit `<profile>/package.json` to the new exact version.
2. `npm install --package-lock-only --registry https://registry.npmjs.org/`. A
   plain `npm install` writes your configured registry's host into every
   resolved URL, and this tree is published.
3. Re-audit as above and update the table.

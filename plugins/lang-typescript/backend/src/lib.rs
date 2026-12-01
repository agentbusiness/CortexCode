//! The TypeScript language pack (`lang-typescript`): `.ts` / `.tsx` / `.js` files and
//! `package.json` manifests for the code graph, typescript-language-server for diagnostics and
//! navigation, tsc / npm test / eslint as verifiers, and the TypeScript skills in `data/skills`.

pub mod js;
pub mod jsx;
pub mod npm;
pub mod rewrite;
pub mod server;

use cc_lang_kit::cc_protocol::RpcError;
use cc_lang_kit::cc_protocol::contracts::lang::{FileFacts, LanguageInfo, RewriteParams, RewriteResult, RewriteTarget, Runner, Server, SourceFile, Verifier};
use cc_lang_kit::lsp::ServerSpec;
use cc_lang_kit::{ExtractContext, FoundServer, LanguagePack, PackEnv, Sample};
use js::Dialect;
use std::path::{Path, PathBuf};

/// The pack. `home` is CortexCode's home: the server's fallback TypeScript lives in its toolchains.
pub struct TypeScriptPack {
    home: PathBuf,
}

impl TypeScriptPack {
    pub fn new(home: PathBuf) -> Self {
        Self { home }
    }
}

/// The probe's sample: definitions of every kind the extractor names.
const SAMPLE: &str = r#"import { readFile } from "node:fs/promises";

/** A key-value store. */
export interface Get {
  get(key: string): number | undefined;
}

export type Entry = { key: string; value: number };

export enum Kind {
  A,
  B = 2,
}

export class Store implements Get {
  private items = new Map<string, number>();

  get(key: string): number | undefined {
    return this.items.get(key);
  }
}

export namespace Config {
  export const path = "config.json";
}

export async function load(file: string): Promise<Store> {
  const store = new Store();
  await readFile(file, "utf8");
  return store;
}

describe("store", () => {
  it("is empty", () => {
    expect(new Store().get("x")).toBeUndefined();
  });
});
"#;

/// ESLint configuration files (flat config, then the legacy `.eslintrc` forms).
const ESLINT_CONFIGS: &[&str] = &[
    "eslint.config.js",
    "eslint.config.mjs",
    "eslint.config.cjs",
    "eslint.config.ts",
    "eslint.config.mts",
    "eslint.config.cts",
    ".eslintrc.js",
    ".eslintrc.cjs",
    ".eslintrc.yaml",
    ".eslintrc.yml",
    ".eslintrc.json",
    ".eslintrc",
];

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

impl LanguagePack for TypeScriptPack {
    fn id(&self) -> &str {
        "typescript"
    }

    fn name(&self) -> &str {
        "TypeScript"
    }

    fn version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    /// Names and symbol-id prefixes are the code graph's (the memory plugin's `Lang::name` and
    /// `Lang::sid_prefix`), so ids stay the same whichever extractor produced the facts.
    fn languages(&self) -> Vec<LanguageInfo> {
        let language = |name: &str, prefix: &str, extensions: &[&str], filenames: &[&str], shebangs: &[&str]| LanguageInfo {
            name: name.into(),
            sid_prefix: prefix.into(),
            extensions: strings(extensions),
            filenames: strings(filenames),
            shebangs: strings(shebangs),
            ..LanguageInfo::default()
        };
        vec![
            language("typescript", "js", &["ts", "mts", "cts"], &[], &[]),
            language("tsx", "js", &["tsx"], &[], &[]),
            language("javascript", "js", &["js", "jsx", "mjs", "cjs"], &[], &["node"]),
            language("package.json", "npm", &[], &["package.json"], &[]),
        ]
    }

    fn extract(&self, language: &str, file: &SourceFile, ctx: &ExtractContext, facts: &mut FileFacts) {
        match language {
            "typescript" => js::extract(Dialect::TypeScript, &file.text, facts),
            "tsx" => js::extract(Dialect::Tsx, &file.text, facts),
            "javascript" => js::extract(Dialect::JavaScript, &file.text, facts),
            "package.json" => npm::extract(&file.path, &file.text, ctx, facts),
            _ => {}
        }
    }

    fn sample(&self) -> Sample {
        Sample {
            path: "src/store.ts".into(),
            text: SAMPLE.into(),
            expect: strings(&["Get", "Get.get", "Entry", "Kind", "Kind.B", "Store", "Store.items", "Store.get", "Config", "Config.path", "load", "test:store > is empty"]),
        }
    }

    /// Tools run only from the project's own `node_modules/.bin` (`npx --no` never installs: an
    /// install is the user's to approve); `npm test` runs the package's test script.
    fn caches(&self) -> Vec<String> {
        vec!["node_modules".to_owned()]
    }

    fn runs(&self) -> Vec<Runner> {
        vec![
            Runner::new("build", &["npm", "run", "build"]),
            Runner::new("build", &["pnpm", "build"]),
            Runner::new("build", &["pnpm", "run", "build"]),
            Runner::new("build", &["yarn", "build"]),
            Runner::new("build", &["bun", "run", "build"]),
            Runner::new("build", &["tsc"]),
            Runner::new("test", &["npx", "jest"]),
            Runner::new("test", &["npx", "vitest"]),
            Runner::new("test", &["npx", "playwright", "test"]),
            Runner::new("test", &["jest"]),
            Runner::new("test", &["vitest"]),
            Runner::new("test", &["pnpm", "test"]),
            Runner::new("test", &["yarn", "test"]),
            Runner::new("test", &["bun", "test"]),
            Runner::new("server", &["npm", "start"]),
            Runner::new("server", &["npm", "run", "dev"]),
            Runner::new("server", &["npm", "run", "start"]),
            Runner::new("server", &["pnpm", "dev"]),
            Runner::new("server", &["pnpm", "start"]),
            Runner::new("server", &["yarn", "dev"]),
            Runner::new("server", &["yarn", "start"]),
            Runner::new("server", &["npx", "vite"]),
            Runner::new("server", &["npx", "next", "dev"]),
            Runner::new("run", &["node"]),
            Runner::new("run", &["npx", "tsx"]),
            Runner::new("run", &["tsx"]),
            Runner::new("run", &["npx", "ts-node"]),
            Runner::new("run", &["ts-node"]),
            Runner::new("run", &["bun"]),
            Runner::new("run", &["deno"]),
            Runner::new("run", &["npm", "run"]),
            Runner::new("run", &["pnpm", "run"]),
            Runner::new("run", &["yarn", "run"]),
            Runner::new("run", &["npx"]),
        ]
    }

    fn verifiers(&self) -> Vec<Verifier> {
        let verifier = |name: &str, kind: &str, args: &[&str], when: &[&str]| Verifier {
            files: Vec::new(),            name: name.into(),
            kind: kind.into(),
            command: strings(args),
            when: strings(when),
            requires: strings(&[args[0]]),
        };
        vec![
            verifier("tsc --noEmit", "build", &["npx", "--no", "--", "tsc", "--noEmit", "-p", "."], &["tsconfig.json"]),
            // The test script's runner (jest, vitest) fails when it finds no tests.
            Verifier { files: strings(&["**/*.test.*", "**/*.spec.*", "**/__tests__/**"]), ..verifier("npm test", "test", &["npm", "test"], &["package.json"]) },
            verifier("eslint", "lint", &["npx", "--no", "--", "eslint", "."], ESLINT_CONFIGS),
        ]
    }

    /// The project's own dev script, with the address its tool answers on by default. Each
    /// applies only to a project whose `package.json` has the script (the consumer checks it and
    /// takes a port the script names), so the order is the order of trust: a tool known by its
    /// config file, then a tool known by its package, then any `dev`, `start` or `preview` script.
    fn servers(&self) -> Vec<Server> {
        let server = |name: &str, script: &str, url: &str, when: &[&str], ready: Option<&str>| Server {
            name: name.into(),
            command: if script == "start" { strings(&["npm", "start"]) } else { strings(&["npm", "run", script]) },
            url: url.into(),
            when: strings(when),
            requires: strings(&["npm"]),
            ready: ready.map(str::to_owned),
        };
        vec![
            server("next", "dev", "http://localhost:3000/", &["next.config.js", "next.config.mjs", "next.config.ts", "next.config.cjs"], Some("Local:")),
            server("astro", "dev", "http://localhost:4321/", &["astro.config.mjs", "astro.config.ts", "astro.config.js", "astro.config.cjs"], Some("Local")),
            server("sveltekit", "dev", "http://localhost:5173/", &["svelte.config.js", "svelte.config.ts", "svelte.config.mjs"], Some("Local:")),
            server("vite", "dev", "http://localhost:5173/", &["vite.config.ts", "vite.config.js", "vite.config.mjs", "vite.config.mts", "vite.config.cjs", "node_modules/vite/package.json"], Some("Local:")),
            server("create-react-app", "start", "http://localhost:3000/", &["node_modules/react-scripts/package.json"], Some("Compiled")),
            server("dev script", "dev", "http://localhost:3000/", &["package.json"], None),
            server("start script", "start", "http://localhost:3000/", &["package.json"], None),
            server("vite preview", "preview", "http://localhost:4173/", &["package.json"], None),
        ]
    }

    fn server(&self) -> Option<ServerSpec> {
        Some(server::spec(&self.home))
    }

    /// Exact edits of elements in JSX and in Vue, Svelte and Astro templates ([`rewrite`]).
    fn rewrite_targets(&self) -> Vec<RewriteTarget> {
        rewrite::targets()
    }

    fn rewrite(&self, params: RewriteParams) -> Result<RewriteResult, RpcError> {
        rewrite::rewrite(params)
    }

    fn locate_server(&self, env: &PackEnv, root: Option<&Path>) -> Result<FoundServer, String> {
        server::locate(&env.toolchains, root)
    }

    fn install_server(&self, env: &PackEnv, log: &mut Vec<String>) -> Result<(), String> {
        server::install(&env.toolchains, log)
    }
}

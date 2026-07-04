import js from "@eslint/js";
import tseslint from "typescript-eslint";
import reactHooks from "eslint-plugin-react-hooks";

export default tseslint.config(
  // Lint the app source only — not build output, the Rust tree, or sibling projects.
  { ignores: ["dist/", "src-tauri/", "target/", "node_modules/", "supplywatch/", "*.config.js"] },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  {
    files: ["src/**/*.{ts,tsx}"],
    plugins: { "react-hooks": reactHooks },
    rules: {
      ...reactHooks.configs.recommended.rules,
      // exhaustive-deps IS the value here (catches stale closures like the ones
      // this review found). But react-hooks 7's set-state-in-effect fires on the
      // legitimate "sync form fields when the edited item changes" pattern — off.
      "react-hooks/set-state-in-effect": "off",
      // Generated data module (worldcountries) and FFI-ish shims use these legitimately.
      "@typescript-eslint/no-explicit-any": "off",
      // Empty catch = deliberate best-effort (localStorage, openPath, etc.).
      "no-empty": ["error", { allowEmptyCatch: true }],
    },
  },
);

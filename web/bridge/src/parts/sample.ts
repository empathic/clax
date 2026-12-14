// The `sample` capability's page side: loaded once the shell grants `sample`
// to the page's first use("sample") (the polyfill) or use of `clax.sample`, never
// with the other capabilities' members (parts/caps.ts).
export { SAMPLE_METHODS, sampleNamespace } from "../caps/sample";

/** The one source of motion timing. index.ts hands MORPH_MS to the stylesheets as --morph-ms; they derive every other duration from it. */
export const MORPH_MS = 200;

const reduced = (): boolean => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
export const morphMs = (): number => (reduced() ? 0 : MORPH_MS);

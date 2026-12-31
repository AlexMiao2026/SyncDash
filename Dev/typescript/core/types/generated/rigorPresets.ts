// Generated from syncdash::job::rigor by `npm run gen:types`. Do not edit.
import type { RigorSettingsDto } from "./RigorSettingsDto";

export const RIGOR_DEFAULTS: Record<string, RigorSettingsDto> = {
  "quick": {"evidence":"none","use_cache":false,"escalate":false,"verify_writes":false},
  "fast": {"evidence":"sampled","use_cache":true,"escalate":true,"verify_writes":false},
  "balanced": {"evidence":"sampled","use_cache":true,"escalate":true,"verify_writes":true},
  "standard": {"evidence":"sampled","use_cache":false,"escalate":true,"verify_writes":true},
  "paranoid": {"evidence":"full","use_cache":false,"escalate":false,"verify_writes":true},
  "custom": {"evidence":"sampled","use_cache":false,"escalate":true,"verify_writes":true},
};

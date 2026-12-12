export const DREAMING_SLP_NAME = "Dreaming-SLP";
export const DREAMING_SLP_SLUG = "dreaming-slp";
export const DREAMING_SLP_APP_ID = "org.dreamingslp.desktop";
export const DREAMING_SLP_STATE_ROOT = ".dreaming-slp";
export const DREAMING_SLP_HOME_ENV = "DREAMING_SLP_HOME";
export const DREAMING_SLP_PRIVATE_DESKTOP_ENV = "DREAMING_SLP_PRIVATE_DESKTOP";

export const DREAMING_SLP_PRIVATE_SERVER_ENV = {
  [DREAMING_SLP_PRIVATE_DESKTOP_ENV]: "1",
  T3CODE_TELEMETRY_ENABLED: "false",
  T3CODE_OTEL_SDK_DISABLED: "true",
} as const;

export function dreamingSlpScheme(isDevelopment: boolean): string {
  return isDevelopment ? "dreaming-slp-dev" : DREAMING_SLP_SLUG;
}

import { useState, useRef, useEffect, useCallback } from "react";
import { useAtom, useSetAtom } from "jotai";
import { Trans, useTranslation } from "react-i18next";
import { useAuth } from "../hooks/useAuth";
import { isAuthenticatedAtom, authTokensAtom } from "../atoms/auth";
import { tvModeAtom, tvSignInReturnAtom } from "../atoms/tv";
import {
  getSavedCredentials,
  getDefaultCredentials,
  hasPkceDefaults,
  parseTokenData,
  startPkceLoginWindow,
  startPkceBrowserLogin,
  completePkceBrowserLogin,
} from "../api/tidal";
import i18n from "../i18n";
import { formatSoneError, safeErrorMessage } from "../lib/errorUtils";
import {
  Loader2,
  ExternalLink,
  ClipboardPaste,
  KeyRound,
  Eye,
  EyeOff,
  Info,
  Smartphone,
  Globe,
  Import,
  HelpCircle,
  X,
  ArrowLeft,
  AlertTriangle,
  ChevronRight,
} from "lucide-react";
import { QRCodeSVG } from "qrcode.react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { listen } from "@tauri-apps/api/event";
import type { AuthTokens } from "../types";
import Icon from "./Icon";

type AuthMethod = "device" | "pkce" | "import";
type SimpleTab = "pkce" | "loginCode";
type View = "simple" | "advanced";

/** Check if a Tauri IPC error looks like a credential/auth rejection (401/403). */
function isCredentialRelatedError(err: unknown): boolean {
  const parsed =
    typeof err === "string"
      ? (() => {
          try {
            return JSON.parse(err);
          } catch {
            return null;
          }
        })()
      : err;
  if (!parsed || typeof parsed !== "object") return false;
  const p = parsed as any;
  // SoneError::Api { status, body } → { kind: "Api", message: { status, body } }
  if (p.kind === "Api" && p.message?.status) {
    const s = p.message.status;
    return s === 401 || s === 403;
  }
  // Fallback: check body text for common credential-error keywords
  const body = typeof p.message === "string" ? p.message : p.message?.body;
  if (typeof body === "string") {
    const lower = body.toLowerCase();
    return (
      lower.includes("invalid_client") ||
      lower.includes("unauthorized") ||
      (lower.includes("client") && lower.includes("not found"))
    );
  }
  return false;
}

export default function Login() {
  const { t } = useTranslation(["auth", "common"]);
  const {
    startPkceAuth,
    completePkceAuth,
    startDeviceAuth,
    pollDeviceAuth,
    importSession,
    getUserPlaylists,
  } = useAuth();
  const [, setAuthTokens] = useAtom(authTokensAtom);
  const [, setIsAuthenticated] = useAtom(isAuthenticatedAtom);
  const setTvMode = useSetAtom(tvModeAtom);
  const [fromTv, setFromTv] = useAtom(tvSignInReturnAtom);

  // Signed in here, or gone back: the way back is no longer needed.
  useEffect(() => () => setFromTv(false), [setFromTv]);

  const [view, setView] = useState<View>("simple");
  const [simpleTab, setSimpleTab] = useState<SimpleTab>("pkce");
  const [step, setStep] = useState<
    | "idle"
    | "device_pending"
    | "pkce_waiting"
    | "pkce_window_open"
    | "exchanging"
  >("idle");
  const [authMethod, setAuthMethod] = useState<AuthMethod>("device");
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState("");
  const [credentialError, setCredentialError] = useState(false);
  const [hasDefaults, setHasDefaults] = useState(false);
  const [hasPkceEmbedded, setHasPkceEmbedded] = useState(false);

  // Credentials (advanced view)
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [showSecret, setShowSecret] = useState(false);
  const [credentialsLoaded, setCredentialsLoaded] = useState(false);

  // Device code state
  const [userCode, setUserCode] = useState("");
  const [verificationUri, setVerificationUri] = useState("");
  const [qrCodeUrl, setQrCodeUrl] = useState("");
  const deviceCodeRef = useRef<string | null>(null);
  const pollIntervalRef = useRef<ReturnType<typeof setInterval> | null>(null);

  // PKCE state (advanced custom-creds flow)
  const [authorizeUrl, setAuthorizeUrl] = useState("");
  const [pasteUrl, setPasteUrl] = useState("");
  const pkceRef = useRef<{
    codeVerifier: string;
    clientUniqueKey: string;
  } | null>(null);

  // PKCE state (simple/embedded-creds browser failsafe)
  const embeddedPkceRef = useRef<{
    codeVerifier: string;
    clientUniqueKey: string;
  } | null>(null);

  // Token Import state
  const [curlText, setCurlText] = useState("");
  const [responseText, setResponseText] = useState("");
  const [curlMasked, setCurlMasked] = useState(false);
  const [responseMasked, setResponseMasked] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);

  // Help modal
  const [showHelp, setShowHelp] = useState(false);

  // Credentials used for the simple flow (stored separately so they don't
  // get overwritten if the user edits the advanced fields).
  const simpleCredsRef = useRef<{
    clientId: string;
    clientSecret: string;
  } | null>(null);

  // Load saved credentials on mount and decide initial view
  useEffect(() => {
    const loadCreds = async () => {
      const { clientId: savedId, clientSecret: savedSecret } =
        await getSavedCredentials();
      if (savedId) setClientId(savedId);
      if (savedSecret) setClientSecret(savedSecret);

      const defaults = await getDefaultCredentials();
      const pkceAvailable = await hasPkceDefaults();
      setHasPkceEmbedded(pkceAvailable);
      if (defaults.clientId) {
        setHasDefaults(true);
        setSimpleTab(pkceAvailable ? "pkce" : "loginCode");
      } else if (!pkceAvailable) {
        setView("advanced");
      } else {
        setHasDefaults(true);
        setSimpleTab("pkce");
      }

      setCredentialsLoaded(true);
    };
    loadCreds();
  }, []);

  // Auto-mask long pastes
  useEffect(() => {
    if (curlText.length > 200) setCurlMasked(true);
  }, [curlText]);
  useEffect(() => {
    if (responseText.length > 200) setResponseMasked(true);
  }, [responseText]);

  // Cleanup polling on unmount
  useEffect(() => {
    return () => {
      if (pollIntervalRef.current) clearInterval(pollIntervalRef.current);
    };
  }, []);

  // Listen for embedded-webview PKCE results
  useEffect(() => {
    const unsubs: Array<() => void> = [];
    listen<AuthTokens>("pkce-login-success", async (event) => {
      const tokens = event.payload;
      setAuthTokens(tokens);
      setIsAuthenticated(true);
      setStep("exchanging");
      setStatus(i18n.t("auth:status.loadingLibrary"));
      try {
        if (tokens.user_id) await getUserPlaylists(tokens.user_id);
      } catch (err) {
        console.error("Failed to load playlists after PKCE login:", err);
      }
      setStep("idle");
      setStatus("");
    }).then((u) => unsubs.push(u));
    listen<unknown>("pkce-login-error", (event) => {
      setError(
        safeErrorMessage(event.payload, i18n.t("auth:error.pkceFailed")),
      );
      setStep("idle");
      setStatus("");
    }).then((u) => unsubs.push(u));
    listen("pkce-login-cancelled", () => {
      setStep("idle");
      setStatus("");
    }).then((u) => unsubs.push(u));
    return () => {
      unsubs.forEach((u) => u());
    };
  }, [getUserPlaylists, setAuthTokens, setIsAuthenticated]);

  const hasSecret = clientSecret.trim().length > 0;

  const ensureUrl = (uri: string) =>
    uri.startsWith("http") ? uri : `https://${uri}`;

  // ==================== Shared Device Code Flow ====================

  const startDeviceFlow = async (
    id: string,
    secret: string,
    onError: (err: unknown) => void,
  ) => {
    try {
      setError(null);
      setCredentialError(false);
      setStatus(t("status.startingDevice"));

      const resp = await startDeviceAuth(id, secret);

      deviceCodeRef.current = resp.deviceCode;
      setUserCode(resp.userCode);

      const vUri = ensureUrl(resp.verificationUri);
      const vUriComplete = resp.verificationUriComplete
        ? ensureUrl(resp.verificationUriComplete)
        : null;

      setVerificationUri(vUri);
      setQrCodeUrl(vUriComplete || vUri);
      setStep("device_pending");
      setStatus("");

      try {
        await openUrl(vUriComplete || vUri);
      } catch {
        window.open(vUriComplete || vUri, "_blank");
      }

      const interval = Math.max(resp.interval || 5, 5) * 1000;
      pollIntervalRef.current = setInterval(async () => {
        if (!deviceCodeRef.current) return;
        try {
          const tokens = await pollDeviceAuth(
            deviceCodeRef.current,
            id,
            secret,
          );
          if (tokens) {
            if (pollIntervalRef.current) clearInterval(pollIntervalRef.current);
            pollIntervalRef.current = null;
            setStep("exchanging");
            setStatus(t("status.loadingLibrary"));
            if (tokens.user_id) await getUserPlaylists(tokens.user_id);
            setStep("idle");
            setStatus("");
          }
        } catch (err: any) {
          if (pollIntervalRef.current) clearInterval(pollIntervalRef.current);
          pollIntervalRef.current = null;
          onError(err);
          setStep("idle");
        }
      }, interval);
    } catch (err: any) {
      onError(err);
      setStep("idle");
      setStatus("");
    }
  };

  // ==================== Simple Flow — Login Code (embedded credentials) ====================

  const handleSimpleLoginCode = async () => {
    const creds = await getDefaultCredentials();
    if (!creds.clientId) {
      setError(t("error.noEmbeddedCredentials"));
      return;
    }
    simpleCredsRef.current = creds;
    await startDeviceFlow(creds.clientId, creds.clientSecret, (err) => {
      setError(formatSoneError(err));
      if (isCredentialRelatedError(err)) {
        setCredentialError(true);
      }
    });
  };

  // ==================== Simple Flow — PKCE (embedded webview) ====================

  const handleSimplePkceWindow = async () => {
    setError(null);
    setStep("pkce_window_open");
    setStatus(t("status.waitingForBrowser"));
    try {
      await startPkceLoginWindow();
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("idle");
      setStatus("");
    }
  };

  // ==================== Simple Flow — PKCE (browser failsafe) ====================

  const handleSimplePkceBrowser = async () => {
    setError(null);
    try {
      const params = await startPkceBrowserLogin();
      embeddedPkceRef.current = {
        codeVerifier: params.codeVerifier,
        clientUniqueKey: params.clientUniqueKey,
      };
      setAuthorizeUrl(params.authorizeUrl);
      setStep("pkce_waiting");
      setStatus("");
      try {
        await openUrl(params.authorizeUrl);
      } catch {
        window.open(params.authorizeUrl, "_blank");
      }
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("idle");
    }
  };

  const handleSubmitEmbeddedUrl = async () => {
    if (!pasteUrl.trim() || !embeddedPkceRef.current) return;
    try {
      let code: string | null = null;
      try {
        const url = new URL(pasteUrl.trim());
        code = url.searchParams.get("code");
      } catch {
        if (pasteUrl.trim().length > 10 && !pasteUrl.includes(" "))
          code = pasteUrl.trim();
      }
      if (!code) {
        setError(t("error.codeNotFound"));
        return;
      }
      setStep("exchanging");
      setStatus(t("status.completing"));
      const tokens = await completePkceBrowserLogin(
        code,
        embeddedPkceRef.current.codeVerifier,
        embeddedPkceRef.current.clientUniqueKey,
      );
      setAuthTokens(tokens);
      setIsAuthenticated(true);
      setStatus(t("status.loadingLibrary"));
      if (tokens.user_id) await getUserPlaylists(tokens.user_id);
      setStep("idle");
      setStatus("");
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("pkce_waiting");
      setStatus("");
    }
  };

  // ==================== Device Code Flow (advanced) ====================

  const handleDeviceLogin = async () => {
    if (!clientId.trim()) {
      setError(t("error.clientIdRequired"));
      return;
    }
    await startDeviceFlow(clientId.trim(), clientSecret.trim(), (err) => {
      setError(formatSoneError(err));
    });
  };

  // ==================== PKCE Flow (advanced custom creds) ====================

  const handlePkceLogin = async () => {
    if (!clientId.trim()) {
      setError(t("error.clientIdRequired"));
      return;
    }
    if (!clientSecret.trim()) {
      setError(t("error.clientSecretRequired"));
      return;
    }

    try {
      setError(null);
      setStep("exchanging");
      setStatus(t("status.preparing"));
      const params = await startPkceAuth(clientId.trim());
      pkceRef.current = {
        codeVerifier: params.codeVerifier,
        clientUniqueKey: params.clientUniqueKey,
      };
      setAuthorizeUrl(params.authorizeUrl);
      setStep("pkce_waiting");
      setStatus("");
      try {
        await openUrl(params.authorizeUrl);
      } catch {
        window.open(params.authorizeUrl, "_blank");
      }
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("idle");
    }
  };

  const handleSubmitUrl = async () => {
    // Embedded-creds (simple) PKCE in-progress?
    if (embeddedPkceRef.current) {
      await handleSubmitEmbeddedUrl();
      return;
    }
    if (!pasteUrl.trim() || !pkceRef.current) return;
    try {
      let code: string | null = null;
      try {
        const url = new URL(pasteUrl.trim());
        code = url.searchParams.get("code");
      } catch {
        if (pasteUrl.trim().length > 10 && !pasteUrl.includes(" "))
          code = pasteUrl.trim();
      }
      if (!code) {
        setError(t("error.codeNotFound"));
        return;
      }
      setStep("exchanging");
      setStatus(t("status.completing"));
      const tokens = await completePkceAuth(
        code,
        pkceRef.current.codeVerifier,
        pkceRef.current.clientUniqueKey,
        clientId.trim(),
        clientSecret.trim(),
      );
      setStatus(t("status.loadingLibrary"));
      if (tokens.user_id) await getUserPlaylists(tokens.user_id);
      setStep("idle");
      setStatus("");
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("pkce_waiting");
      setStatus("");
    }
  };

  // ==================== Token Import Flow ====================

  const handleTokenImport = async () => {
    if (!curlText.trim() && !responseText.trim()) return;
    setImporting(true);
    setImportError(null);

    try {
      let parsedClientId: string | undefined;
      let parsedClientSecret: string | undefined;
      let parsedRefreshToken: string | undefined;
      let parsedAccessToken: string | undefined;

      if (curlText.trim()) {
        const r = await parseTokenData(curlText.trim());
        parsedClientId = r.clientId || undefined;
        parsedClientSecret = r.clientSecret || undefined;
        if (r.refreshToken) parsedRefreshToken = r.refreshToken;
        if (r.accessToken) parsedAccessToken = r.accessToken;
      }

      if (responseText.trim()) {
        const r = await parseTokenData(responseText.trim());
        if (r.accessToken) parsedAccessToken = r.accessToken;
        if (r.refreshToken) parsedRefreshToken = r.refreshToken;
        if (r.clientId && !parsedClientId) parsedClientId = r.clientId;
      }

      if (!parsedClientId) {
        setImportError(t("error.clientIdNotFound"));
        return;
      }
      if (!parsedRefreshToken && !parsedAccessToken) {
        setImportError(t("error.tokensNotFound"));
        return;
      }

      setStep("exchanging");
      setStatus(t("status.importing"));
      setError(null);

      const tokens = await importSession(
        parsedClientId,
        parsedClientSecret || "",
        parsedRefreshToken || "",
        parsedAccessToken,
      );

      setStatus(t("status.loadingLibrary"));
      if (tokens.user_id) await getUserPlaylists(tokens.user_id);
      setStep("idle");
      setStatus("");
    } catch (err: any) {
      setError(formatSoneError(err));
      setStep("idle");
      setStatus("");
    } finally {
      setImporting(false);
    }
  };

  // ==================== Helpers ====================

  const handlePaste = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) setPasteUrl(text);
    } catch {}
  };

  const pasteTo = async (setter: (v: string) => void) => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) setter(text);
    } catch {}
  };

  const reset = useCallback(() => {
    setError(null);
    setCredentialError(false);
    setStep("idle");
    setStatus("");
    setPasteUrl("");
    setAuthorizeUrl("");
    setUserCode("");
    setVerificationUri("");
    setQrCodeUrl("");
    pkceRef.current = null;
    embeddedPkceRef.current = null;
    deviceCodeRef.current = null;
    simpleCredsRef.current = null;
    if (pollIntervalRef.current) {
      clearInterval(pollIntervalRef.current);
      pollIntervalRef.current = null;
    }
  }, []);

  if (!credentialsLoaded) {
    return (
      <div className="flex items-center justify-center h-full w-full bg-gradient-to-br from-th-overlay via-th-base to-th-overlay">
        <Loader2 className="animate-spin text-th-accent" size={32} />
      </div>
    );
  }

  return (
    <div className="relative flex items-center justify-center h-full w-full bg-gradient-to-br from-th-overlay via-th-base to-th-overlay">
      {fromTv && (
        <button
          autoFocus
          onClick={() => {
            setFromTv(false);
            setTvMode(true);
          }}
          className="absolute top-4 left-4 inline-flex items-center gap-2 px-3.5 py-2 rounded-full text-[13px] font-medium text-th-text-muted bg-th-surface/60 border border-th-border-subtle hover:text-th-text-primary hover:bg-th-surface-hover transition-colors focus-visible:outline-2 focus-visible:outline-th-accent"
        >
          <ArrowLeft size={14} />
          {t("backToTv")}
        </button>
      )}
      <div className="text-center p-10 bg-th-surface/60 backdrop-blur-sm rounded-2xl shadow-2xl border border-th-border-subtle max-w-lg w-full mx-4 max-h-[90vh] overflow-y-auto">
        {/* Header */}
        <div className="mb-6 flex items-center justify-center gap-0">
          <div className="w-10 h-12 text-th-accent">
            <Icon />
          </div>
          <h1 className="text-4xl font-bold tracking-tight text-th-text-primary">
            ONE
          </h1>
        </div>

        {/* ==================== Simple View — Idle ==================== */}
        {view === "simple" && step === "idle" && (
          <>
            <p className="text-th-text-muted mb-6 text-lg">{t("connect")}</p>

            {/* Top-level method tabs */}
            {hasPkceEmbedded && (
              <div className="flex justify-center mb-6">
                <div className="relative grid grid-cols-2 w-[260px] bg-th-overlay rounded-full p-1 border border-th-border-subtle">
                  {/* Sliding active-tab indicator */}
                  <span
                    aria-hidden
                    className="absolute top-1 bottom-1 left-1 w-[calc(50%-0.25rem)] bg-th-accent rounded-full shadow-sm transition-transform duration-300 ease-out"
                    style={{
                      transform:
                        simpleTab === "pkce"
                          ? "translateX(0)"
                          : "translateX(100%)",
                    }}
                  />
                  <button
                    onClick={() => {
                      setSimpleTab("pkce");
                      setError(null);
                      setCredentialError(false);
                    }}
                    className={`relative z-10 py-2 text-[13px] font-medium rounded-full transition-colors duration-300 ${
                      simpleTab === "pkce"
                        ? "text-th-on-accent"
                        : "text-th-text-muted hover:text-th-text-primary"
                    }`}
                  >
                    PKCE
                  </button>
                  <button
                    onClick={() => {
                      setSimpleTab("loginCode");
                      setError(null);
                      setCredentialError(false);
                    }}
                    className={`relative z-10 py-2 text-[13px] font-medium rounded-full transition-colors duration-300 ${
                      simpleTab === "loginCode"
                        ? "text-th-on-accent"
                        : "text-th-text-muted hover:text-th-text-primary"
                    }`}
                  >
                    {t("loginCode")}
                  </button>
                </div>
              </div>
            )}

            {/* Error banner */}
            {error && (
              <div className="mb-6 p-4 bg-red-900/30 border border-red-700/50 rounded-lg text-red-400 text-sm text-left break-words overflow-hidden">
                <p
                  className="whitespace-pre-wrap break-words"
                  style={{ overflowWrap: "anywhere" }}
                >
                  {error}
                </p>
                {credentialError && (
                  <button
                    onClick={() => {
                      setError(null);
                      setCredentialError(false);
                      setView("advanced");
                    }}
                    className="mt-3 flex items-center gap-2 text-[13px] text-amber-400 hover:text-amber-300 transition-colors"
                  >
                    <AlertTriangle size={14} />
                    {t("credentialsOutdated")}
                  </button>
                )}
                {!credentialError && (
                  <button
                    onClick={() => setError(null)}
                    className="mt-2 block w-full text-center underline text-red-300 hover:text-red-200"
                  >
                    {t("common:dismiss")}
                  </button>
                )}
              </div>
            )}

            {status ? (
              <div className="flex flex-col items-center justify-center gap-4 py-6">
                <Loader2 className="animate-spin text-th-accent" size={24} />
                <p className="text-th-text-muted text-[14px]">{status}</p>
              </div>
            ) : (
              <div className="flex flex-col items-center">
                {simpleTab === "pkce" && hasPkceEmbedded ? (
                  <>
                    <p className="text-[12px] text-th-text-faint mb-5">
                      {t("simple.pkceNote")}
                    </p>
                    <button
                      onClick={handleSimplePkceWindow}
                      className="w-full px-6 py-3.5 bg-th-accent text-th-on-accent font-bold rounded-full hover:scale-[1.02] hover:brightness-110 transition-all text-[16px] shadow-xl"
                    >
                      {t("simple.signIn")}
                    </button>
                    <button
                      onClick={handleSimplePkceBrowser}
                      className="mt-3 inline-flex items-center gap-1.5 text-[12px] text-th-text-faint hover:text-th-text-muted transition-colors"
                    >
                      <ExternalLink size={11} />
                      {t("simple.openInBrowser")}
                    </button>
                  </>
                ) : (
                  <>
                    <p className="text-[12px] text-th-text-faint mb-5">
                      <Trans
                        t={t}
                        i18nKey="simple.codeNote"
                        components={{
                          site: <span className="text-th-text-faint" />,
                        }}
                      />
                    </p>
                    <button
                      onClick={handleSimpleLoginCode}
                      className="w-full px-6 py-3.5 bg-th-accent text-th-on-accent font-bold rounded-full hover:scale-[1.02] hover:brightness-110 transition-all text-[16px] shadow-xl"
                    >
                      {t("getLoginCode")}
                    </button>
                    {/* Spacer to match the PKCE tab's "Open in browser" link height */}
                    <div className="mt-3 h-[18px]" aria-hidden />
                  </>
                )}
              </div>
            )}

            <div className="mt-7 pt-4 border-t border-th-border-subtle/40">
              <button
                onClick={() => {
                  setError(null);
                  setCredentialError(false);
                  setView("advanced");
                }}
                className="inline-flex items-center gap-1 text-[12px] text-th-text-faint hover:text-th-text-muted transition-colors"
              >
                {t("useCustomCredentials")}
                <ChevronRight size={13} />
              </button>
            </div>
          </>
        )}

        {/* ==================== PKCE Window Open (simple, embedded webview) ==================== */}
        {step === "pkce_window_open" && (
          <div className="flex flex-col items-center gap-5 py-4">
            <Loader2 className="animate-spin text-th-accent" size={32} />
            <p className="text-th-text-muted text-[14px]">
              {t("waiting.window")}
            </p>
            <button
              onClick={reset}
              className="text-[12px] text-th-text-faint hover:text-th-text-muted transition-colors"
            >
              {t("common:cancel")}
            </button>
          </div>
        )}

        {/* ==================== Device Pending (shared) ==================== */}
        {step === "device_pending" && (
          <div className="flex flex-col gap-5">
            <div className="text-left bg-th-overlay rounded-xl p-6 border border-th-border-subtle">
              <p className="text-[14px] text-th-text-muted mb-4">
                {t("waiting.scan")}
              </p>
              <div className="flex items-center justify-center py-3">
                <span className="text-4xl font-mono font-bold tracking-[0.3em] text-th-text-primary">
                  {userCode}
                </span>
              </div>

              {/* QR Code */}
              {qrCodeUrl && (
                <div className="flex justify-center my-4">
                  <div className="bg-white rounded-xl p-3">
                    <QRCodeSVG value={qrCodeUrl} size={160} level="M" />
                  </div>
                </div>
              )}

              <div className="flex items-center justify-center gap-2 mt-2 mb-4">
                <span className="text-[13px] text-th-text-faint">
                  {verificationUri}
                </span>
              </div>
              <button
                onClick={async () => {
                  try {
                    await openUrl(verificationUri);
                  } catch {
                    window.open(verificationUri, "_blank");
                  }
                }}
                className="w-full flex items-center justify-center gap-2 px-4 py-2.5 bg-th-hl-med hover:bg-th-inset rounded-full text-[13px] text-th-text-primary font-medium transition-colors"
              >
                <ExternalLink size={14} />
                {t("waiting.openAddress", { address: verificationUri })}
              </button>
            </div>
            <div className="flex items-center justify-center gap-3 text-th-text-faint">
              <Loader2 className="animate-spin" size={16} />
              <span className="text-[13px]">{t("waiting.authorization")}</span>
            </div>
            <button
              onClick={reset}
              className="text-[12px] text-th-text-faint hover:text-th-text-muted transition-colors"
            >
              {t("common:cancel")}
            </button>
          </div>
        )}

        {/* ==================== Advanced View — Idle ==================== */}
        {view === "advanced" && step === "idle" && (
          <>
            {/* Back button — only shown when embedded defaults are available */}
            {hasDefaults && (
              <button
                onClick={() => {
                  setError(null);
                  setView("simple");
                }}
                className="flex items-center gap-1.5 text-[13px] text-th-text-faint hover:text-th-text-muted transition-colors mb-4"
              >
                <ArrowLeft size={14} />
                {t("common:back")}
              </button>
            )}

            <p className="text-th-text-muted mb-2 text-lg">
              {t("connectToStream")}
            </p>
            <button
              onClick={() => setShowHelp(true)}
              className="flex items-center gap-1.5 text-[13px] text-th-accent/70 hover:text-th-accent mx-auto mb-6 transition-colors"
            >
              <HelpCircle size={14} />
              {t("help.title")}
            </button>

            {/* Credentials */}
            <div
              className={`text-left bg-th-overlay rounded-xl p-5 border border-th-border-subtle mb-4 transition-opacity ${
                authMethod === "import" ? "opacity-70 cursor-not-allowed" : ""
              }`}
            >
              <div className="flex items-center gap-2 mb-4">
                <KeyRound size={16} className="text-th-accent" />
                <span className="text-[14px] text-th-text-primary font-medium">
                  {t("credentials.title")}
                </span>
                {authMethod === "import" && (
                  <span className="text-[10px] text-th-text-faint ml-auto">
                    {t("credentials.extracted")}
                  </span>
                )}
              </div>

              <div className="space-y-3">
                <div>
                  <div className="flex items-center justify-between mb-1">
                    <label className="text-[12px] text-th-text-faint">
                      {t("credentials.clientId")}{" "}
                      <span className="text-red-400/70">*</span>
                    </label>
                    <span className="text-[10px] text-th-text-disabled">
                      {t("credentials.required")}
                    </span>
                  </div>
                  <input
                    type="text"
                    value={authMethod === "import" ? "" : clientId}
                    onChange={(e) => setClientId(e.target.value)}
                    disabled={authMethod === "import"}
                    placeholder={
                      authMethod === "import"
                        ? t("credentials.autoExtracted")
                        : t("credentials.clientIdPlaceholder")
                    }
                    className="w-full bg-th-surface border border-th-border-subtle rounded-lg px-3 py-2.5 text-[13px] text-th-text-primary placeholder-th-text-disabled outline-none focus:border-th-accent/50 font-mono disabled:cursor-not-allowed disabled:placeholder-th-text-faint"
                  />
                </div>

                <div>
                  <div className="flex items-center justify-between mb-1">
                    <label className="text-[12px] text-th-text-faint">
                      {t("credentials.clientSecret")}
                    </label>
                    <span className="text-[10px] text-th-text-disabled">
                      {t("credentials.optional")}
                    </span>
                  </div>
                  <div className="relative">
                    <input
                      type={showSecret ? "text" : "password"}
                      value={authMethod === "import" ? "" : clientSecret}
                      onChange={(e) => setClientSecret(e.target.value)}
                      disabled={authMethod === "import"}
                      placeholder={
                        authMethod === "import"
                          ? t("credentials.autoExtracted")
                          : t("credentials.clientSecretPlaceholder")
                      }
                      className="w-full bg-th-surface border border-th-border-subtle rounded-lg px-3 py-2.5 pr-10 text-[13px] text-th-text-primary placeholder-th-text-disabled outline-none focus:border-th-accent/50 font-mono disabled:cursor-not-allowed disabled:placeholder-th-text-faint"
                    />
                    <button
                      type="button"
                      onClick={() => setShowSecret(!showSecret)}
                      disabled={authMethod === "import"}
                      className="absolute right-2.5 top-1/2 -translate-y-1/2 text-th-text-faint hover:text-th-text-faint transition-colors disabled:cursor-not-allowed"
                    >
                      {showSecret ? <EyeOff size={15} /> : <Eye size={15} />}
                    </button>
                  </div>
                </div>
              </div>

              {clientId.trim() && authMethod !== "import" && (
                <div
                  className={`mt-4 flex items-start gap-2 p-2.5 rounded-lg text-[12px] ${
                    hasSecret
                      ? "bg-emerald-900/20 border border-emerald-700/30 text-emerald-400"
                      : "bg-blue-900/20 border border-blue-700/30 text-blue-400"
                  }`}
                >
                  <Info size={14} className="shrink-0 mt-0.5" />
                  {hasSecret ? (
                    <span>
                      <Trans
                        t={t}
                        i18nKey="credentials.hiResMode"
                        components={{ b: <span className="font-medium" /> }}
                      />
                    </span>
                  ) : (
                    <span>
                      <Trans
                        t={t}
                        i18nKey="credentials.losslessMode"
                        components={{ b: <span className="font-medium" /> }}
                      />
                    </span>
                  )}
                </div>
              )}

              <p className="text-[11px] text-th-text-disabled mt-3">
                {t("credentials.storage")}
              </p>
            </div>

            {/* Auth Method Tabs */}
            <div className="text-left bg-th-overlay rounded-xl border border-th-border-subtle mb-6 overflow-hidden">
              <div className="flex border-b border-th-border-subtle">
                {(
                  [
                    ["device", Smartphone, t("device.tab")],
                    ["pkce", Globe, "PKCE"],
                    ["import", Import, t("import.tab")],
                  ] as const
                ).map(([id, TabIcon, label]) => (
                  <button
                    key={id}
                    onClick={() => {
                      setAuthMethod(id as AuthMethod);
                      setError(null);
                      setImportError(null);
                    }}
                    className={`flex-1 flex items-center justify-center gap-1.5 px-3 py-3 text-[12px] font-medium transition-colors ${
                      authMethod === id
                        ? "text-th-accent bg-th-accent/[0.06] border-b-2 border-th-accent"
                        : "text-th-text-faint hover:text-th-text-faint"
                    }`}
                  >
                    <TabIcon size={13} />
                    {label}
                  </button>
                ))}
              </div>

              <div className="p-5">
                {/* ---- Device Code ---- */}
                {authMethod === "device" && (
                  <>
                    <p className="text-[12px] text-th-text-faint mb-2">
                      <Trans
                        t={t}
                        i18nKey="device.note"
                        components={{
                          site: <span className="text-th-text-faint" />,
                        }}
                      />
                    </p>
                    <p className="text-[11px] text-amber-400/70 mb-4">
                      {t("device.requirement")}
                    </p>
                    <button
                      onClick={handleDeviceLogin}
                      disabled={!clientId.trim()}
                      className="w-full px-6 py-3 bg-th-accent text-th-on-accent font-bold rounded-full hover:scale-[1.02] hover:brightness-110 transition-all text-[15px] shadow-xl disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:scale-100"
                    >
                      {t("getLoginCode")}
                    </button>
                  </>
                )}

                {/* ---- PKCE ---- */}
                {authMethod === "pkce" && (
                  <>
                    <p className="text-[12px] text-th-text-faint mb-2">
                      {t("pkce.note")}
                    </p>
                    <p className="text-[11px] text-amber-400/70 mb-4">
                      {t("pkce.requirement")}
                    </p>
                    <button
                      onClick={handlePkceLogin}
                      disabled={!clientId.trim() || !hasSecret}
                      className="w-full px-6 py-3 bg-th-accent text-th-on-accent font-bold rounded-full hover:scale-[1.02] hover:brightness-110 transition-all text-[15px] shadow-xl disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:scale-100"
                    >
                      {t("pkce.login")}
                    </button>
                  </>
                )}

                {/* ---- Token Import ---- */}
                {authMethod === "import" && (
                  <>
                    <p className="text-[12px] text-th-text-faint mb-4">
                      <Trans
                        t={t}
                        i18nKey="import.note"
                        components={{
                          em: <span className="text-th-text-faint" />,
                        }}
                      />
                    </p>

                    {/* cURL field */}
                    <div className="mb-3">
                      <div className="flex items-center justify-between mb-1">
                        <label className="text-[11px] text-th-text-faint font-medium">
                          {t("import.curl")}
                        </label>
                        <button
                          onClick={() => pasteTo(setCurlText)}
                          className="flex items-center gap-1 text-[10px] text-th-text-faint hover:text-th-text-primary transition-colors"
                        >
                          <ClipboardPaste size={10} />
                          {t("import.paste")}
                        </button>
                      </div>
                      <div className="relative">
                        <textarea
                          value={curlText}
                          onChange={(e) => {
                            setCurlText(e.target.value);
                            setImportError(null);
                          }}
                          placeholder={t("import.curlPlaceholder")}
                          rows={2}
                          className={`w-full bg-th-surface border border-th-border-subtle rounded-lg px-3 py-2 text-[11px] text-th-text-primary placeholder-th-text-disabled outline-none focus:border-th-accent/50 font-mono resize-none ${
                            curlMasked && curlText.length > 0
                              ? "[-webkit-text-security:disc]"
                              : ""
                          }`}
                        />
                        {curlText.length > 0 && (
                          <button
                            type="button"
                            onClick={() => setCurlMasked(!curlMasked)}
                            className="absolute right-2 top-2 text-th-text-disabled hover:text-th-text-faint transition-colors"
                          >
                            {curlMasked ? (
                              <Eye size={11} />
                            ) : (
                              <EyeOff size={11} />
                            )}
                          </button>
                        )}
                      </div>
                      <p className="text-[10px] text-th-text-disabled mt-0.5">
                        {t("import.curlNote")}
                      </p>
                    </div>

                    {/* Response body field */}
                    <div className="mb-3">
                      <div className="flex items-center justify-between mb-1">
                        <label className="text-[11px] text-th-text-faint font-medium">
                          {t("import.response")}
                        </label>
                        <button
                          onClick={() => pasteTo(setResponseText)}
                          className="flex items-center gap-1 text-[10px] text-th-text-faint hover:text-th-text-primary transition-colors"
                        >
                          <ClipboardPaste size={10} />
                          {t("import.paste")}
                        </button>
                      </div>
                      <div className="relative">
                        <textarea
                          value={responseText}
                          onChange={(e) => {
                            setResponseText(e.target.value);
                            setImportError(null);
                          }}
                          placeholder={t("import.responsePlaceholder")}
                          rows={2}
                          className={`w-full bg-th-surface border border-th-border-subtle rounded-lg px-3 py-2 text-[11px] text-th-text-primary placeholder-th-text-disabled outline-none focus:border-th-accent/50 font-mono resize-none ${
                            responseMasked && responseText.length > 0
                              ? "[-webkit-text-security:disc]"
                              : ""
                          }`}
                        />
                        {responseText.length > 0 && (
                          <button
                            type="button"
                            onClick={() => setResponseMasked(!responseMasked)}
                            className="absolute right-2 top-2 text-th-text-disabled hover:text-th-text-faint transition-colors"
                          >
                            {responseMasked ? (
                              <Eye size={11} />
                            ) : (
                              <EyeOff size={11} />
                            )}
                          </button>
                        )}
                      </div>
                      <p className="text-[10px] text-th-text-disabled mt-0.5">
                        {t("import.responseNote")}
                      </p>
                    </div>

                    {importError && (
                      <p className="text-[11px] text-red-400 mb-3">
                        {importError}
                      </p>
                    )}

                    <button
                      onClick={handleTokenImport}
                      disabled={
                        (!curlText.trim() && !responseText.trim()) || importing
                      }
                      className="w-full px-6 py-3 bg-th-accent text-th-on-accent font-bold rounded-full hover:scale-[1.02] hover:brightness-110 transition-all text-[15px] shadow-xl disabled:opacity-40 disabled:cursor-not-allowed disabled:hover:scale-100"
                    >
                      {importing ? (
                        <span className="flex items-center justify-center gap-2">
                          <Loader2 size={16} className="animate-spin" />
                          {t("import.importing")}
                        </span>
                      ) : (
                        t("import.submit")
                      )}
                    </button>
                  </>
                )}
              </div>
            </div>
          </>
        )}

        {/* ==================== PKCE Waiting ==================== */}
        {step === "pkce_waiting" && (
          <div className="flex flex-col gap-5">
            <div className="text-left bg-th-overlay rounded-xl p-5 border border-th-border-subtle">
              <div className="flex items-start gap-3 mb-4">
                <div className="w-7 h-7 rounded-full bg-th-accent/20 flex items-center justify-center shrink-0 mt-0.5">
                  <span className="text-[13px] font-bold text-th-accent">
                    1
                  </span>
                </div>
                <div>
                  <p className="text-[14px] text-th-text-primary font-medium">
                    {t("pkce.step1")}
                  </p>
                  <p className="text-[12px] text-th-text-faint mt-1">
                    {t("pkce.step1Note")}
                  </p>
                </div>
              </div>
              <div className="flex items-start gap-3 mb-4">
                <div className="w-7 h-7 rounded-full bg-th-accent/20 flex items-center justify-center shrink-0 mt-0.5">
                  <span className="text-[13px] font-bold text-th-accent">
                    2
                  </span>
                </div>
                <div>
                  <p className="text-[14px] text-th-text-primary font-medium">
                    {t("pkce.step2")}
                  </p>
                  <p className="text-[12px] text-th-text-faint mt-1">
                    {t("pkce.step2Note")}
                  </p>
                </div>
              </div>
              <div className="flex items-start gap-3">
                <div className="w-7 h-7 rounded-full bg-th-accent/20 flex items-center justify-center shrink-0 mt-0.5">
                  <span className="text-[13px] font-bold text-th-accent">
                    3
                  </span>
                </div>
                <div className="flex-1">
                  <p className="text-[14px] text-th-text-primary font-medium mb-2">
                    {t("pkce.step3")}
                  </p>
                  <div className="flex gap-2">
                    <input
                      type="text"
                      value={pasteUrl}
                      onChange={(e) => setPasteUrl(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") handleSubmitUrl();
                      }}
                      placeholder="https://tidal.com/android/login/auth?code=..."
                      className="flex-1 bg-th-surface border border-th-border-subtle rounded-lg px-3 py-2 text-[13px] text-th-text-primary placeholder-th-text-disabled outline-none focus:border-th-accent/50 min-w-0"
                    />
                    <button
                      onClick={handlePaste}
                      className="px-3 py-2 bg-th-hl-med hover:bg-th-inset rounded-lg text-th-text-muted hover:text-th-text-primary transition-colors shrink-0"
                    >
                      <ClipboardPaste size={16} />
                    </button>
                  </div>
                </div>
              </div>
            </div>
            <div className="flex gap-3">
              <button
                onClick={async () => {
                  try {
                    await openUrl(authorizeUrl);
                  } catch {
                    window.open(authorizeUrl, "_blank");
                  }
                }}
                className="flex-1 flex items-center justify-center gap-2 px-4 py-2.5 bg-th-hl-med hover:bg-th-inset rounded-full text-[13px] text-th-text-primary font-medium transition-colors"
              >
                <ExternalLink size={14} />
                {t("pkce.openLogin")}
              </button>
              <button
                onClick={handleSubmitUrl}
                disabled={!pasteUrl.trim()}
                className="flex-1 px-4 py-2.5 bg-th-accent text-th-on-accent rounded-full text-[13px] font-bold hover:brightness-110 transition-all disabled:opacity-40 disabled:cursor-not-allowed"
              >
                {t("completeLogin")}
              </button>
            </div>
            <button
              onClick={reset}
              className="text-[12px] text-th-text-faint hover:text-th-text-muted transition-colors"
            >
              {t("common:cancel")}
            </button>
          </div>
        )}

        {/* ==================== Loading ==================== */}
        {step === "exchanging" && (
          <div className="flex flex-col items-center gap-4 py-8">
            <Loader2 className="animate-spin text-th-accent" size={32} />
            <p className="text-th-text-muted">
              {status || t("status.completing")}
            </p>
          </div>
        )}

        {/* ==================== Error (advanced view) ==================== */}
        {view === "advanced" && error && step === "idle" && (
          <div className="mt-5 p-4 bg-red-900/30 border border-red-700/50 rounded-lg text-red-400 text-sm text-left break-words overflow-hidden">
            <p
              className="whitespace-pre-wrap break-words"
              style={{ overflowWrap: "anywhere" }}
            >
              {error}
            </p>
            <button
              onClick={() => setError(null)}
              className="mt-2 block w-full text-center underline text-red-300 hover:text-red-200"
            >
              {t("common:dismiss")}
            </button>
          </div>
        )}
      </div>

      {/* ==================== Help Modal ==================== */}
      {showHelp && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm"
          onClick={() => setShowHelp(false)}
        >
          <div
            className="relative bg-th-surface border border-th-modal-edge rounded-2xl shadow-2xl max-w-lg w-full mx-4 p-6 max-h-[80vh] overflow-y-auto"
            onClick={(e) => e.stopPropagation()}
          >
            <button
              onClick={() => setShowHelp(false)}
              className="absolute top-4 right-4 text-th-text-faint hover:text-th-text-primary transition-colors"
            >
              <X size={18} />
            </button>

            <h2 className="text-[16px] font-bold text-th-text-primary mb-4">
              {t("help.title")}
            </h2>

            <div className="space-y-4 text-[13px] text-th-text-muted leading-relaxed">
              <p>{t("help.intro")}</p>

              <p>
                <Trans
                  t={t}
                  i18nKey="help.source"
                  components={{
                    b: <span className="text-th-text-primary font-medium" />,
                    site: (
                      <span className="text-th-text-faint font-mono text-[12px]" />
                    ),
                    warning: <span className="text-red-400 font-medium" />,
                  }}
                />
              </p>

              <p>{t("help.obtaining")}</p>

              <div>
                <p className="text-th-text-primary font-medium mb-2">
                  {t("help.bothTitle")}
                </p>
                <p className="mb-2">{t("help.both")}</p>
                <ul className="list-disc list-inside space-y-1.5 ml-1">
                  <li>
                    <Trans
                      t={t}
                      i18nKey="help.deviceCode"
                      components={{
                        b: (
                          <span className="text-th-text-primary font-medium" />
                        ),
                      }}
                    />
                  </li>
                  <li>
                    <Trans
                      t={t}
                      i18nKey="help.pkce"
                      components={{
                        b: (
                          <span className="text-th-text-primary font-medium" />
                        ),
                      }}
                    />
                  </li>
                </ul>
              </div>

              <div>
                <p className="text-th-text-primary font-medium mb-2">
                  {t("help.safeTitle")}
                </p>
                <p>{t("help.safe")}</p>
              </div>

              <hr className="border-th-border-subtle" />

              <p className="text-[11px] text-th-text-disabled leading-relaxed">
                {t("help.disclaimer")}
              </p>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

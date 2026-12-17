import {
  AlertCircle,
  AlertTriangle,
  KeyRound,
  Plus,
  Trash2,
} from "lucide-react";
import { useState, type FormEvent } from "react";

import type {
  ApiKeyCreated,
  ApiKeyView,
  ApiKeysResponse,
} from "../api/types";
import { CopyButton } from "../components/CopyButton";
import { Dialog } from "../components/Dialog";
import { Button, Chip, IconButton } from "../components/ui";
import { useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import { formatBeijingShort } from "../lib/format";
import { useToast } from "../components/Toast";

export interface KeysCardProps {
  keys: ApiKeysResponse | null;
  onCreateKey: (name: string) => Promise<ApiKeyCreated>;
  onRevokeKey: (id: string) => Promise<void>;
}

export function KeysCard({ keys, onCreateKey, onRevokeKey }: KeysCardProps) {
  const { t, lang } = useI18n();
  const toast = useToast();

  const [createOpen, setCreateOpen] = useState(false);
  const [name, setName] = useState("");
  const [creating, setCreating] = useState(false);
  const [createError, setCreateError] = useState<string | null>(null);
  const [created, setCreated] = useState<ApiKeyCreated | null>(null);

  const [revokeTarget, setRevokeTarget] = useState<ApiKeyView | null>(null);
  const [revoking, setRevoking] = useState(false);
  const [revokeError, setRevokeError] = useState<string | null>(null);

  const openCreate = () => {
    setName("");
    setCreateError(null);
    setCreated(null);
    setCreateOpen(true);
  };

  const closeCreate = () => {
    if (creating) {
      return;
    }
    setCreateOpen(false);
    setCreated(null);
    setCreateError(null);
    setName("");
  };

  const submitCreate = async (event: FormEvent) => {
    event.preventDefault();
    if (creating) {
      return;
    }
    setCreating(true);
    setCreateError(null);
    try {
      const result = await onCreateKey(name.trim());
      setCreated(result);
      toast.push("success", t("keys.created"));
    } catch (error) {
      setCreateError(errorMessage(error));
    } finally {
      setCreating(false);
    }
  };

  const openRevoke = (key: ApiKeyView) => {
    setRevokeError(null);
    setRevokeTarget(key);
  };

  const closeRevoke = () => {
    if (revoking) {
      return;
    }
    setRevokeTarget(null);
    setRevokeError(null);
  };

  const submitRevoke = async () => {
    if (!revokeTarget || revoking) {
      return;
    }
    setRevoking(true);
    setRevokeError(null);
    try {
      await onRevokeKey(revokeTarget.id);
      toast.push("success", t("keys.revoked"));
      setRevokeTarget(null);
    } catch (error) {
      setRevokeError(errorMessage(error));
    } finally {
      setRevoking(false);
    }
  };

  const list = keys?.data ?? [];
  const isLastManagedKey =
    keys !== null &&
    revokeTarget !== null &&
    keys.managed <= 1 &&
    keys.static === 0;
  const baseUrl = `${window.location.origin}/v1`;

  return (
    <section className="card keys-card" aria-labelledby="keys-title">
      <header className="card-head">
        <div className="title-line">
          <h2 id="keys-title">{t("keys.title")}</h2>
          {keys ? <span className="count-badge">{keys.managed}</span> : null}
        </div>
        <Button size="sm" variant="primary" onClick={openCreate}>
          <Plus size={14} aria-hidden="true" />
          {t("keys.create")}
        </Button>
      </header>

      {keys?.open ? (
        <div className="notice notice-warn" role="status">
          <AlertTriangle size={14} aria-hidden="true" />
          <span>{t("keys.openWarning")}</span>
        </div>
      ) : null}

      {keys && keys.static > 0 ? (
        <p className="keys-static-note">
          {t("keys.staticNote", { count: keys.static })}
        </p>
      ) : null}

      {keys === null ? (
        <p className="section-note card-pad">{t("common.loading")}</p>
      ) : list.length === 0 ? (
        <div className="empty-state keys-empty">
          <p className="empty-title">{t("keys.emptyTitle")}</p>
          <p className="empty-body">{t("keys.emptyBody")}</p>
        </div>
      ) : (
        <ul className="key-list">
          {list.map((key) => (
            <li key={key.id} className="key-row">
              <span className="key-icon" aria-hidden="true">
                <KeyRound size={14} />
              </span>
              <div className="key-main">
                <span className="key-name">{key.name || "API key"}</span>
                <span className="key-preview mono">{key.preview}</span>
              </div>
              <span className="key-created">
                {t("keys.createdAt", {
                  time: formatBeijingShort(key.createdAt, lang),
                })}
              </span>
              <IconButton
                size="sm"
                tone="danger"
                label={`${t("keys.revoke")} · ${key.name || "API key"}`}
                onClick={() => openRevoke(key)}
              >
                <Trash2 size={13} aria-hidden="true" />
              </IconButton>
            </li>
          ))}
        </ul>
      )}

      <Dialog
        open={createOpen}
        onClose={closeCreate}
        dismissible={created === null && !creating}
        labelledBy="key-dialog-title"
        className="dialog-narrow"
      >
        {created ? (
          <div className="dialog-body">
            <div className="dialog-head">
              <h2 id="key-dialog-title">{t("keys.dialog.revealTitle")}</h2>
            </div>
            <p className="dialog-note">{t("keys.dialog.revealBody")}</p>
            <div className="secret-block">
              <div className="secret-head">
                <span>{t("keys.dialog.keyLabel")}</span>
                <CopyButton
                  value={created.key}
                  label={t("keys.dialog.copyKey")}
                  showLabel
                />
              </div>
              <code className="secret-value mono">{created.key}</code>
            </div>
            <div className="secret-row">
              <div>
                <span className="field-label">{t("keys.dialog.baseUrl")}</span>
                <code className="inline-code mono">{baseUrl}</code>
              </div>
              <CopyButton
                value={baseUrl}
                label={t("keys.dialog.copyBase")}
                showLabel
              />
            </div>
            <pre className="code-example" aria-label={t("keys.dialog.example")}>
{`curl ${baseUrl}/chat/completions \\
  -H "Authorization: Bearer <YOUR_API_KEY>" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"glm-5.2","messages":[{"role":"user","content":"hi"}]}'`}
            </pre>
            <div className="dialog-actions">
              <Button variant="primary" onClick={closeCreate}>
                {t("keys.dialog.saved")}
              </Button>
            </div>
          </div>
        ) : (
          <form className="dialog-body" onSubmit={(event) => void submitCreate(event)}>
            <div className="dialog-head">
              <h2 id="key-dialog-title">{t("keys.dialog.createTitle")}</h2>
              <IconButton size="sm" label={t("common.close")} onClick={closeCreate}>
                <span aria-hidden="true">×</span>
              </IconButton>
            </div>
            <label className="field">
              <span className="field-label">{t("keys.dialog.nameLabel")}</span>
              <input
                className="input"
                value={name}
                data-autofocus
                autoFocus
                maxLength={64}
                placeholder={t("keys.dialog.namePlaceholder")}
                onChange={(event) => setName(event.target.value)}
              />
            </label>
            {createError ? (
              <div className="form-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <span>{createError}</span>
              </div>
            ) : null}
            <div className="dialog-actions">
              <Button variant="secondary" disabled={creating} onClick={closeCreate}>
                {t("common.cancel")}
              </Button>
              <Button variant="primary" type="submit" disabled={creating}>
                {creating ? t("keys.dialog.creating") : t("keys.dialog.create")}
              </Button>
            </div>
          </form>
        )}
      </Dialog>

      <Dialog
        open={revokeTarget !== null}
        onClose={closeRevoke}
        dismissible={!revoking}
        labelledBy="revoke-dialog-title"
        className="dialog-narrow"
      >
        <div className="dialog-body">
          <div className="dialog-head">
            <h2 id="revoke-dialog-title">{t("keys.revokeTitle")}</h2>
          </div>
          <p className="dialog-note">
            {t("keys.revokeBody", { name: revokeTarget?.name || "API key" })}
          </p>
          {isLastManagedKey ? (
            <div className="notice notice-warn" role="note">
              <AlertTriangle size={14} aria-hidden="true" />
              <span>{t("keys.revokeLastWarning")}</span>
            </div>
          ) : null}
          {revokeTarget ? (
            <div className="revoke-target">
              <Chip tone="neutral">{revokeTarget.name || "API key"}</Chip>
              <span className="mono">{revokeTarget.preview}</span>
            </div>
          ) : null}
          {revokeError ? (
            <div className="form-error" role="alert">
              <AlertCircle size={14} aria-hidden="true" />
              <span>{revokeError}</span>
            </div>
          ) : null}
          <div className="dialog-actions">
            <Button variant="secondary" disabled={revoking} onClick={closeRevoke}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="danger"
              disabled={revoking}
              onClick={() => void submitRevoke()}
            >
              {revoking ? t("common.saving") : t("keys.revokeConfirm")}
            </Button>
          </div>
        </div>
      </Dialog>
    </section>
  );
}

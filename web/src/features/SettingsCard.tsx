import { SlidersHorizontal } from "lucide-react";
import { useId, useState } from "react";

import type { ModelsConfig, ModelsResponse, PoolMode, Settings } from "../api/types";
import { useToast } from "../components/Toast";
import { Button, Segmented, Spinner, Switch } from "../components/ui";
import { useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import { ModelsDialog } from "./ModelsDialog";

export interface SettingsCardProps {
  settings: Settings | null;
  onPatchSettings: (patch: { poolMode?: PoolMode; welfareEnabled?: boolean }) => Promise<void>;
  onLoadModels: () => Promise<{ config: ModelsConfig; models: ModelsResponse }>;
  onSaveModels: (models: string[] | null) => Promise<void>;
}

export function SettingsCard({
  settings,
  onPatchSettings,
  onLoadModels,
  onSaveModels,
}: SettingsCardProps) {
  const { t } = useI18n();
  const toast = useToast();
  const titleId = useId();
  const [busy, setBusy] = useState<"pool" | "welfare" | null>(null);
  const [modelsOpen, setModelsOpen] = useState(false);

  const patchPoolMode = async (poolMode: PoolMode) => {
    if (!settings || busy || settings.poolMode === poolMode) {
      return;
    }
    setBusy("pool");
    try {
      await onPatchSettings({ poolMode });
      toast.push("success", t("settings.poolUpdated"));
    } catch (error) {
      toast.push("error", `${t("settings.failed")}: ${errorMessage(error)}`);
    } finally {
      setBusy(null);
    }
  };

  const patchWelfare = async (welfareEnabled: boolean) => {
    if (!settings || busy || settings.welfareEnabled === welfareEnabled) {
      return;
    }
    setBusy("welfare");
    try {
      await onPatchSettings({ welfareEnabled });
      toast.push("success", t("settings.updated"));
    } catch (error) {
      toast.push("error", `${t("settings.failed")}: ${errorMessage(error)}`);
    } finally {
      setBusy(null);
    }
  };

  return (
    <section className="card settings-card" aria-labelledby={titleId}>
      <header className="card-head">
        <div className="title-line">
          <h2 id={titleId}>{t("settings.title")}</h2>
        </div>
        <SlidersHorizontal size={15} className="head-icon" aria-hidden="true" />
      </header>

      {settings === null ? (
        <div className="card-pad loading-row">
          <Spinner />
          <span>{t("common.loading")}</span>
        </div>
      ) : (
        <div className="settings-list">
          <div className="settings-row">
            <div className="settings-copy">
              <span className="settings-label">{t("settings.pool")}</span>
              <span className="settings-hint">{t("settings.poolHint")}</span>
              <span className="settings-hint settings-hint-warn">
                {t("settings.poolClearHint")}
              </span>
            </div>
            <Segmented<PoolMode>
              label={t("settings.pool")}
              value={settings.poolMode}
              disabled={busy !== null}
              onChange={(mode) => void patchPoolMode(mode)}
              options={[
                { value: "auto", label: t("settings.poolAuto") },
                { value: "manual", label: t("settings.poolManual") },
              ]}
            />
          </div>

          <div className="settings-row">
            <div className="settings-copy">
              <span className="settings-label">{t("settings.welfare")}</span>
              <span className="settings-hint">{t("settings.welfareHint")}</span>
            </div>
            <Switch
              checked={settings.welfareEnabled}
              disabled={busy !== null}
              label={t("settings.welfare")}
              onChange={(next) => void patchWelfare(next)}
            />
          </div>

          <div className="settings-row">
            <div className="settings-copy">
              <span className="settings-label">{t("settings.models")}</span>
              <span className="settings-value">
                {settings.models.length === 0
                  ? t("settings.modelsAll")
                  : t("settings.modelsCount", { count: settings.models.length })}
              </span>
            </div>
            <Button size="sm" variant="secondary" onClick={() => setModelsOpen(true)}>
              {t("settings.manage")}
            </Button>
          </div>
        </div>
      )}

      <ModelsDialog
        open={modelsOpen}
        onClose={() => setModelsOpen(false)}
        onLoad={onLoadModels}
        onSave={async (models) => {
          await onSaveModels(models);
          toast.push("success", t("models.saved"));
        }}
      />
    </section>
  );
}

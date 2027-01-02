import { AlertCircle, AlertTriangle, Check, ListChecks, Search, Star } from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";

import type { ModelEntry, ModelsConfig, ModelsResponse } from "../api/types";
import { Dialog } from "../components/Dialog";
import { Button, Chip, Spinner } from "../components/ui";
import { type TranslationKey, useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import { formatBeijingShort, formatTokenCount } from "../lib/format";
import {
  modelEntryMatches,
  modelSummary,
  resolveModelSelection,
  savesAsAdvertiseAll,
  serializeModelSelection,
} from "../lib/models";

const SOURCE_KEYS: Record<string, TranslationKey> = {
  remote: "models.source.remote",
  bundled: "models.source.bundled",
  none: "models.source.none",
};

const MODALITY_KEYS: Record<string, TranslationKey> = {
  text: "models.modalities.text",
  image: "models.modalities.image",
  audio: "models.modalities.audio",
  video: "models.modalities.video",
};

interface ModelMeta {
  primary: string[];
  secondary: string[];
}

/** Builds the visible metadata lines; the first carries input and thinking controls. */
function modelMeta(
  entry: ModelEntry,
  t: (key: TranslationKey, vars?: Record<string, string | number>) => string,
): ModelMeta {
  const primary: string[] = [];
  const secondary: string[] = [];
  const summary = modelSummary(entry);
  if (summary.inputs.length > 0) {
    const modalities = summary.inputs
      .map((modality) => {
        const key = MODALITY_KEYS[modality];
        return key ? t(key) : modality;
      })
      .join("+");
    primary.push(t("models.inputs", { modalities }));
  }
  if (summary.reasoningEfforts.length > 0) {
    const count = summary.reasoningEfforts.length;
    let think = t(count === 1 ? "models.thinkEffortOne" : "models.thinkEfforts", {
      count,
      efforts: summary.reasoningEfforts.join("/"),
    });
    if (
      summary.defaultEffort &&
      (count > 1 || summary.defaultEffort !== summary.reasoningEfforts[0])
    ) {
      think += t("models.thinkDefault", { effort: summary.defaultEffort });
    }
    if (summary.canDisableThinking) {
      think += t("models.thinkDisable");
    }
    primary.push(think);
  } else if (summary.fixedEffort) {
    primary.push(t("models.thinkFixed", { effort: summary.fixedEffort }));
  } else if (summary.reasoning) {
    primary.push(t("models.thinkUnknown"));
  }
  if (summary.context) {
    secondary.push(t("models.context", { tokens: formatTokenCount(summary.context) }));
  }
  if (summary.output) {
    secondary.push(t("models.maxOutput", { tokens: formatTokenCount(summary.output) }));
  }
  if (summary.tools) {
    secondary.push(t("models.tools"));
  }
  if (summary.reasoning) {
    secondary.push(t("models.reasoning"));
  }
  return { primary, secondary };
}

export interface ModelsDialogProps {
  open: boolean;
  onClose: () => void;
  onLoad: () => Promise<{ config: ModelsConfig; models: ModelsResponse }>;
  onSave: (models: string[] | null) => Promise<void>;
}

export function ModelsDialog({ open, onClose, onLoad, onSave }: ModelsDialogProps) {
  const { t, lang } = useI18n();
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [config, setConfig] = useState<ModelsConfig | null>(null);
  const [catalogue, setCatalogue] = useState<ModelsResponse | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [staleSelected, setStaleSelected] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState("");
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [validation, setValidation] = useState<string | null>(null);
  const titleId = useId();
  const loadSeq = useRef(0);

  const load = useCallback(async () => {
    const seq = loadSeq.current + 1;
    loadSeq.current = seq;
    setLoading(true);
    setLoadError(null);
    setSaveError(null);
    setValidation(null);
    try {
      const result = await onLoad();
      if (loadSeq.current !== seq) {
        return;
      }
      setConfig(result.config);
      setCatalogue(result.models);
      const ids = result.models.models.map((entry) => entry.id);
      if (result.config.advertising === "all" || result.config.models.length === 0) {
        setSelected(new Set(ids));
        setStaleSelected(new Set());
      } else {
        const resolved = resolveModelSelection(result.config.models, ids);
        setSelected(new Set(resolved.selected));
        setStaleSelected(new Set(resolved.stale));
      }
    } catch (error) {
      if (loadSeq.current !== seq) {
        return;
      }
      setLoadError(errorMessage(error));
    } finally {
      if (loadSeq.current === seq) {
        setLoading(false);
      }
    }
  }, [onLoad]);

  useEffect(() => {
    if (!open) {
      loadSeq.current += 1;
      return;
    }
    setQuery("");
    setConfig(null);
    setCatalogue(null);
    setSelected(new Set());
    setStaleSelected(new Set());
    setLoading(false);
    setLoadError(null);
    setSaving(false);
    setSaveError(null);
    setValidation(null);
    void load();
    return () => {
      loadSeq.current += 1;
    };
  }, [open, load]);

  const entries = catalogue?.models ?? [];
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) {
      return entries;
    }
    return entries.filter(
      (entry) =>
        entry.id.toLowerCase().includes(needle) ||
        (entry.name ?? "").toLowerCase().includes(needle) ||
        (entry.description ?? "").toLowerCase().includes(needle),
    );
  }, [entries, query]);

  const catalogueIds = useMemo(() => entries.map((entry) => entry.id), [entries]);
  // The saved list is the source for stale entries and pattern rules; the
  // checkboxes are the edit in progress and never feed back into it.
  const savedEntries = useMemo(
    () => (config?.advertising === "listed" ? config.models : []),
    [config],
  );
  const resolved = useMemo(
    () => resolveModelSelection(savedEntries, catalogueIds),
    [savedEntries, catalogueIds],
  );
  const staleEntries = resolved.stale;
  const live = catalogue !== null && catalogue.source === "remote" && catalogue.stale !== true;
  const sourceLabel = catalogue ? t(SOURCE_KEYS[catalogue.source] ?? "models.source.none") : "";
  const snapshotDate = catalogue?.snapshotDate ?? "—";
  const staleTitle = live
    ? t("models.staleTitle", { count: staleEntries.length })
    : t("models.staleTitleUnknown", { count: staleEntries.length });
  const staleHint = live ? t("models.staleHint") : t("models.staleHintUnknown");
  const staleChip = live ? t("models.staleChip") : t("models.staleChipUnknown");
  const keptPatterns = useMemo(
    () =>
      resolved.patterns.filter((entry) => {
        const matched = catalogueIds.filter((id) => modelEntryMatches(entry, id));
        return matched.length > 0 && matched.every((id) => selected.has(id));
      }),
    [resolved.patterns, catalogueIds, selected],
  );
  const allSelected =
    entries.length > 0 && selected.size === entries.length && staleSelected.size === 0;
  const advertisingAll = config?.advertising === "all";

  const toggle = (id: string) => {
    setValidation(null);
    setSaveError(null);
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const toggleStale = (entry: string) => {
    setValidation(null);
    setSaveError(null);
    setStaleSelected((current) => {
      const next = new Set(current);
      if (next.has(entry)) {
        next.delete(entry);
      } else {
        next.add(entry);
      }
      return next;
    });
  };

  const handleShowAll = async () => {
    if (saving) {
      return;
    }
    setSaving(true);
    setSaveError(null);
    setValidation(null);
    try {
      await onSave(null);
      onClose();
    } catch (error) {
      setSaveError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const handleSave = async () => {
    if (saving) {
      return;
    }
    if (selected.size === 0) {
      setValidation(t("models.emptySelection"));
      return;
    }
    setSaving(true);
    setSaveError(null);
    setValidation(null);
    try {
      if (savesAsAdvertiseAll(config?.advertising, allSelected)) {
        await onSave(null);
      } else {
        await onSave(serializeModelSelection(catalogueIds, selected, savedEntries, staleSelected));
      }
      onClose();
    } catch (error) {
      setSaveError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const close = () => {
    if (!saving) {
      onClose();
    }
  };

  return (
    <Dialog
      open={open}
      onClose={close}
      dismissible={!saving}
      labelledBy={titleId}
      className="dialog-wide"
    >
      <div className="dialog-body models-dialog">
        <div className="dialog-head">
          <div>
            <h2 id={titleId}>{t("models.title")}</h2>
            <p className="dialog-note">{t("models.subtitle")}</p>
            {catalogue ? (
              <p className="section-note models-source">
                {catalogue.source === "bundled"
                  ? t("models.catalogueBundled", { date: snapshotDate })
                  : t("models.catalogue", {
                      source: sourceLabel,
                      time: formatBeijingShort(Math.floor(catalogue.fetchedAt / 1000), lang),
                    })}
              </p>
            ) : null}
          </div>
          <Button size="sm" variant="secondary" disabled={saving} onClick={close}>
            {t("common.close")}
          </Button>
        </div>

        {catalogue && (catalogue.source === "bundled" || catalogue.stale === true) ? (
          <div className="notice notice-warn models-notice" role="status">
            <AlertTriangle size={14} aria-hidden="true" />
            <span>
              {catalogue.source === "bundled"
                ? t("models.snapshotWarning", { date: snapshotDate })
                : t("models.refreshWarning")}
            </span>
          </div>
        ) : null}

        {loading ? (
          <div className="dialog-loading">
            <Spinner />
            <span>{t("common.loading")}</span>
          </div>
        ) : loadError ? (
          <div className="inline-error" role="alert">
            <AlertCircle size={14} aria-hidden="true" />
            <div className="inline-error-body">
              <span>{t("models.loadFailed")}</span>
              <code>{loadError}</code>
            </div>
            <Button size="sm" variant="secondary" onClick={() => void load()}>
              {t("models.retry")}
            </Button>
          </div>
        ) : (
          <>
            <div className="models-toolbar">
              <label className="search-field">
                <Search size={14} aria-hidden="true" />
                <input
                  value={query}
                  placeholder={t("models.search")}
                  aria-label={t("models.search")}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
              <span className="models-count">
                {catalogue
                  ? t("models.selected", {
                      selected: selected.size,
                      total: entries.length,
                    })
                  : null}
              </span>
              <Button
                size="sm"
                variant="secondary"
                disabled={saving}
                onClick={() => void handleShowAll()}
              >
                <ListChecks size={13} aria-hidden="true" />
                {t("models.all")}
              </Button>
            </div>

            {catalogue && allSelected && advertisingAll ? (
              <p className="section-note">{t("models.listAllHint")}</p>
            ) : null}
            {keptPatterns.length > 0 ? (
              <p className="section-note">
                {t("models.patterns", { entries: keptPatterns.join(" / ") })}
              </p>
            ) : null}
            {selected.size === 0 && entries.length > 0 ? (
              <div className="notice notice-warn models-notice" role="status">
                <AlertTriangle size={14} aria-hidden="true" />
                <span>{t("models.noneSelectedNote")}</span>
              </div>
            ) : null}

            {entries.length === 0 ? (
              <p className="dialog-empty">{t("models.noCatalogue")}</p>
            ) : visible.length === 0 ? (
              <p className="dialog-empty">{t("models.empty")}</p>
            ) : (
              <fieldset className="model-list" aria-label={t("models.title")}>
                {visible.map((entry) => {
                  const checked = selected.has(entry.id);
                  const free = entry.isFree === true;
                  const priced =
                    entry.creditMultiplier !== null && entry.creditMultiplier !== undefined
                      ? true
                      : entry.credits !== undefined;
                  const rate = entry.credits ?? null;
                  const meta = modelMeta(entry, t);
                  const metaTitle = [...meta.primary, ...meta.secondary].join(" · ");
                  return (
                    <label key={entry.id} className={`model-row${checked ? " is-selected" : ""}`}>
                      <input
                        type="checkbox"
                        className="model-check-input"
                        checked={checked}
                        onChange={() => toggle(entry.id)}
                      />
                      <span className={`model-check${checked ? " is-on" : ""}`} aria-hidden="true">
                        {checked ? <Check size={12} /> : null}
                      </span>
                      <span className="model-text">
                        <span className="model-name">
                          {entry.name || entry.id}
                          {entry.name && entry.name !== entry.id ? (
                            <span className="model-id mono">{entry.id}</span>
                          ) : null}
                        </span>
                        {meta.primary.length > 0 ? (
                          <span className="model-meta" title={metaTitle}>
                            {meta.primary.join(" · ")}
                          </span>
                        ) : null}
                        {meta.secondary.length > 0 ? (
                          <span className="model-meta" title={metaTitle}>
                            {meta.secondary.join(" · ")}
                          </span>
                        ) : null}
                        {entry.description ? (
                          <span className="model-desc">{entry.description}</span>
                        ) : null}
                      </span>
                      <span className="model-rate">
                        {free ? (
                          <Chip tone="green" icon={<Star size={10} />}>
                            {t("models.free")}
                          </Chip>
                        ) : priced ? (
                          <>
                            <Chip tone="neutral">{t("models.paid")}</Chip>
                            {rate ? <span className="rate-text">{rate}</span> : null}
                          </>
                        ) : (
                          <Chip tone="neutral">{t("models.unpriced")}</Chip>
                        )}
                      </span>
                    </label>
                  );
                })}
              </fieldset>
            )}

            {staleEntries.length > 0 ? (
              <section className="model-stale" aria-label={staleTitle}>
                <div className="model-stale-head">
                  <AlertTriangle size={14} aria-hidden="true" />
                  <span className="model-stale-title">{staleTitle}</span>
                </div>
                <p className="section-note">{staleHint}</p>
                <fieldset className="model-list model-stale-list" aria-label={staleTitle}>
                  {staleEntries.map((entry) => {
                    const checked = staleSelected.has(entry);
                    return (
                      <label
                        key={entry}
                        className={`model-row is-stale${checked ? " is-selected" : ""}`}
                      >
                        <input
                          type="checkbox"
                          className="model-check-input"
                          checked={checked}
                          onChange={() => toggleStale(entry)}
                        />
                        <span
                          className={`model-check${checked ? " is-on" : ""}`}
                          aria-hidden="true"
                        >
                          {checked ? <Check size={12} /> : null}
                        </span>
                        <span className="model-text">
                          <span className="model-name">
                            <span className="mono">{entry}</span>
                            {entry.endsWith("*") ? (
                              <span className="model-id">{t("models.patternLabel")}</span>
                            ) : null}
                          </span>
                        </span>
                        <span className="model-rate">
                          <Chip tone="warn">{staleChip}</Chip>
                        </span>
                      </label>
                    );
                  })}
                </fieldset>
              </section>
            ) : null}

            {validation ? (
              <div className="form-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <span>{validation}</span>
              </div>
            ) : null}
            {saveError ? (
              <div className="form-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <span>{saveError}</span>
              </div>
            ) : null}

            <div className="dialog-actions">
              <Button variant="secondary" disabled={saving} onClick={close}>
                {t("common.cancel")}
              </Button>
              <Button
                variant="primary"
                disabled={saving || entries.length === 0}
                onClick={() => void handleSave()}
              >
                {saving ? t("models.saving") : t("models.save")}
              </Button>
            </div>
          </>
        )}
      </div>
    </Dialog>
  );
}

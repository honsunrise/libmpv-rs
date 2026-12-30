import { computed, mount, platform, Scroll, signal, Text, View, windowSize } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";
import {
  Mpv,
  type CoverArtData,
  type LibmpvProbeResult,
  type MediaMetadata,
  type ShiftedSubtitles,
  type SubtitleCue,
  type SubtitleFormat,
  type SubtitleSearchMatch,
} from "nsh-mpv";
import {
  Badge,
  EmptyState,
  KeyValueRow,
  KpiCard,
  MeterBar,
  NavItem,
  PillButton,
  SectionCard,
} from "./components";

type TabId = "metadata" | "subtitles" | "timeline" | "mpv_deck";

const FPS_23976_TO_25 = 23.976 / 25.0;

const SAMPLE_ASS = `[Script Info]
Title: MPV Media Studio Demo
ScriptType: v4.00+

[V4+ Styles]
Format: Name, Fontname, Fontsize
Style: Default,Arial,20

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:04.00,Default,Alice,0,0,0,,{\\an8\\b1}Welcome to Media Studio\\NPure-Rust Subtitle Engine
Dialogue: 0,0:00:05.00,0:00:09.00,Default,Bob,0,0,0,,Frame-accurate 23.976fps to 25fps sync
Dialogue: 0,0:00:10.00,0:00:14.00,Sign,Narrator,0,0,0,,Dynamic libmpv & lofty inspection ready
`;

function formatMsClock(ms: number): string {
  const clamped = Math.max(0, Math.round(ms));
  const mins = Math.floor(clamped / 60000);
  const secs = Math.floor((clamped % 60000) / 1000);
  const rem = clamped % 1000;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}.${String(rem).padStart(3, "0")}`;
}

function formatOptional(value: string | number | null | undefined, suffix = ""): string {
  if (value === null || value === undefined || value === "") {
    return "N/A";
  }
  return `${value}${suffix}`;
}

function loadFixtureMetadata(): { meta: MediaMetadata | null; cover: CoverArtData | null } {
  try {
    const meta = Mpv.inspectMediaMetadata("${pluginDir}/sample.mp3");
    const cover = meta.pictures.length > 0 ? Mpv.extractCoverArt("${pluginDir}/sample.mp3", 0) : null;
    return { meta, cover };
  } catch {
    return { meta: null, cover: null };
  }
}

function MetadataTab(props: { meta: MediaMetadata | null; cover: CoverArtData | null }) {
  const m = props.meta;
  const c = props.cover;

  if (!m) {
    return (
      <EmptyState message="No sample.mp3 staged in pluginDir; pure-Rust subtitle and libmpv tabs remain active." />
    );
  }

  return (
    <View class="gap-3">
      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-[260px] flex-1">
          <SectionCard
            title="Track Metadata Tags"
            subtitle="Pure-Rust container inspection via lofty"
            badge={m.format}
            badgeTone="accent"
          >
            <KeyValueRow label="Title" value={formatOptional(m.title)} />
            <KeyValueRow label="Artist" value={formatOptional(m.artist)} />
            <KeyValueRow label="Album" value={formatOptional(m.album)} />
            <KeyValueRow label="Album Artist" value={formatOptional(m.albumArtist)} />
            <KeyValueRow label="Release Year" value={formatOptional(m.year)} />
            <KeyValueRow
              label="Track / Disc"
              value={`${formatOptional(m.trackNumber)}${m.trackTotal ? ` / ${m.trackTotal}` : ""} · Disc ${formatOptional(m.discNumber)}`}
            />
            <KeyValueRow label="Genre" value={formatOptional(m.genre)} />
            <KeyValueRow label="Comment" value={formatOptional(m.comment)} />
          </SectionCard>
        </View>

        <View class="min-w-[260px] flex-1">
          <SectionCard
            title="Audio Stream & Artwork Specs"
            subtitle="Container telemetry and embedded cover art"
            badge={c ? c.mimeType : "No Artwork"}
            badgeTone={c ? "good" : "neutral"}
          >
            <KeyValueRow label="Container Format" value={m.format} />
            <KeyValueRow label="Duration" value={`${formatMsClock(m.durationMs)} (${m.durationMs} ms)`} />
            <KeyValueRow label="Sample Rate" value={formatOptional(m.sampleRateHz, " Hz")} />
            <KeyValueRow label="Channels" value={formatOptional(m.channels, " ch")} />
            <KeyValueRow label="Audio Bitrate" value={formatOptional(m.audioBitrateKbps, " kbps")} />
            <KeyValueRow label="Overall Bitrate" value={formatOptional(m.overallBitrateKbps, " kbps")} />
            <KeyValueRow label="Bit Depth" value={formatOptional(m.bitDepth, "-bit")} />
            {c ? (
              <View class="mt-2 rounded-lg border border-border/70 bg-secondary/40 p-3 gap-1">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-foreground">
                    {`Cover Art: ${c.mimeType} · ${c.byteLength} bytes`}
                  </Text>
                  <Badge
                    label={m.pictures[0]?.pictureType ?? "CoverFront"}
                    tone="good"
                  />
                </View>
                <Text class="text-[11px] text-muted-foreground">
                  {`Description: ${m.pictures[0]?.description ?? "Embedded artwork"} · Base64 payload: ${c.base64.length} chars`}
                </Text>
              </View>
            ) : (
              <EmptyState message="No embedded cover art pictures present in this container." />
            )}
          </SectionCard>
        </View>
      </View>

      {m.customTags.length > 0 ? (
        <SectionCard
          title="Auxiliary & Custom Tags"
          subtitle="Non-standard container frames preserved verbatim"
          badge={`${m.customTags.length} tags`}
        >
          {m.customTags.map((tag) => (
            <KeyValueRow label={tag.key} value={tag.value} />
          ))}
        </SectionCard>
      ) : null}
    </View>
  );
}

function SubtitlesTab(props: {
  targetFormat: SubtitleFormat;
  offsetMs: number;
  fpsScale: number;
  shifted: ShiftedSubtitles;
  converted: string;
  onSelectFormat: (fmt: SubtitleFormat) => void;
  onAdjustOffset: (delta: number) => void;
  onResetOffset: () => void;
  onToggleFpsScale: () => void;
}) {
  const isStretched = () => Math.abs(props.fpsScale - 1.0) > 1e-6;

  return (
    <View class="gap-3">
      <SectionCard
        title="Subtitle Converter & Framerate Sync"
        subtitle="Convert across SRT, WebVTT, and ASS with millisecond offset & 23.976 -> 25.0 fps drift stretch"
        badge={`Offset: ${props.offsetMs}ms`}
        badgeTone={props.offsetMs === 0 && !isStretched() ? "neutral" : "accent"}
      >
        <View class="flex-row flex-wrap items-center gap-2 pt-1">
          {(["srt", "vtt", "ass"] as SubtitleFormat[]).map((fmt) => (
            <PillButton
              label={`Format: ${fmt.toUpperCase()}`}
              active={props.targetFormat === fmt}
              onPress={() => props.onSelectFormat(fmt)}
            />
          ))}
        </View>

        <View class="flex-row flex-wrap items-center gap-2 pt-1">
          <PillButton label="Shift -500ms" onPress={() => props.onAdjustOffset(-500)} />
          <PillButton label="Shift +500ms" onPress={() => props.onAdjustOffset(500)} />
          <PillButton label="Reset Offset" onPress={props.onResetOffset} />
          <PillButton
            label={isStretched() ? "Reset FPS Scale" : "Apply 23.976->25fps"}
            active={isStretched()}
            tone={isStretched() ? "accent" : "neutral"}
            onPress={props.onToggleFpsScale}
          />
        </View>

        <View class="flex-row flex-wrap gap-1.5 pt-1">
          <Badge label={`Target: ${props.targetFormat.toUpperCase()}`} tone="accent" />
          <Badge label={`Cues: ${props.shifted.document.cueCount}`} />
          <Badge label={`Span: ${formatMsClock(props.shifted.document.durationMs)}`} />
          <Badge
            label={isStretched() ? `Scale: ${props.fpsScale.toFixed(5)}x (PAL)` : "Scale: 1.00000x (Native)"}
            tone={isStretched() ? "warn" : "good"}
          />
        </View>
      </SectionCard>

      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-[260px] flex-1">
          <SectionCard
            title="Source Script (ASS)"
            subtitle="Original ASS/SSA dialogue stream with inline override tags"
            badge="Input"
          >
            <View class="rounded-lg border border-border bg-secondary/40 p-3">
              <Text class="text-[11px] font-mono text-foreground">{SAMPLE_ASS.trim()}</Text>
            </View>
          </SectionCard>
        </View>

        <View class="min-w-[260px] flex-1">
          <SectionCard
            title={`Converted Output (${props.targetFormat.toUpperCase()})`}
            subtitle="Live normalized & time-shifted export preview"
            badge={props.targetFormat.toUpperCase()}
            badgeTone="good"
          >
            <View class="rounded-lg border border-border bg-secondary/40 p-3">
              <Text class="text-[11px] font-mono text-foreground">{props.converted}</Text>
            </View>
          </SectionCard>
        </View>
      </View>
    </View>
  );
}

function TimelineSearchTab(props: {
  shifted: ShiftedSubtitles;
  timelineMs: number;
  activeCues: SubtitleCue[];
  searchQuery: string;
  searchHits: SubtitleSearchMatch[];
  onSetTimeline: (ms: number) => void;
  onSearchChange: (q: string) => void;
}) {
  const duration = () => Math.max(1, props.shifted.document.durationMs);
  const progressPct = () => (props.timelineMs / duration()) * 100;

  return (
    <View class="gap-3">
      <SectionCard
        title="Interactive Playback Scrubber"
        subtitle="Inspect active subtitle cues at any millisecond timestamp"
        badge={`@ ${formatMsClock(props.timelineMs)}`}
        badgeTone="accent"
      >
        <MeterBar
          percent={progressPct()}
          tone="accent"
          label={`Timeline Position (${props.timelineMs}ms / ${props.shifted.document.durationMs}ms)`}
          valueLabel={`${Math.min(100, Math.round(progressPct()))}%`}
          height={8}
        />

        <View class="flex-row flex-wrap items-center gap-2 pt-1">
          <PillButton
            label="Jump Timeline"
            tone="accent"
            onPress={() => props.onSetTimeline(props.timelineMs === 2000 ? 6000 : 2000)}
          />
          <PillButton
            label="Cue 1 (2.0s)"
            active={props.timelineMs === 2000}
            onPress={() => props.onSetTimeline(2000)}
          />
          <PillButton
            label="Cue 2 (6.0s)"
            active={props.timelineMs === 6000}
            onPress={() => props.onSetTimeline(6000)}
          />
          <PillButton
            label="Cue 3 (11.0s)"
            active={props.timelineMs === 11000}
            onPress={() => props.onSetTimeline(11000)}
          />
          <PillButton
            label="+1.0s"
            onPress={() => props.onSetTimeline(Math.min(duration(), props.timelineMs + 1000))}
          />
        </View>

        <View class="rounded-lg border border-primary/30 bg-primary/10 p-3 gap-1 mt-1">
          <Text class="text-xs font-semibold text-primary">
            {`Active Cue @ ${props.timelineMs}ms`}
          </Text>
          <Text class="text-sm font-medium text-foreground">
            {props.activeCues.length > 0
              ? props.activeCues
                  .map((c) => `${c.actor ? `[${c.actor}] ` : ""}${c.plainText.replace(/\n/g, " / ")}`)
                  .join(" | ")
              : "(no active cue)"}
          </Text>
        </View>
      </SectionCard>

      <SectionCard
        title="Instant Full-Text Cue Search"
        subtitle="Case-insensitive Unicode search across stripped plain text"
        badge={`Matches: ${props.searchHits.length}`}
        badgeTone={props.searchHits.length > 0 ? "good" : "neutral"}
      >
        <View class="flex-row items-center gap-2">
          <View class="flex-1">
            <Input
              testID="sub-search-input"
              value={props.searchQuery}
              placeholder="Search subtitle cues (e.g. lofty, 23.976, Studio)..."
              onChange={({ value }) => props.onSearchChange(value)}
              class="h-9 rounded-lg border border-border bg-background px-3 text-xs text-foreground"
            />
          </View>
          {props.searchQuery.trim().length > 0 ? (
            <PillButton label="Clear" onPress={() => props.onSearchChange("")} />
          ) : null}
        </View>

        {props.searchQuery.trim().length === 0 ? (
          <View class="gap-1.5 pt-1">
            {props.shifted.document.cues.map((cue) => (
              <View class="rounded-lg border border-border/60 bg-secondary/30 p-2.5 gap-1">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[11px] font-semibold text-primary">
                    {`#${cue.index} · ${formatMsClock(cue.startMs)} --> ${formatMsClock(cue.endMs)}`}
                  </Text>
                  <View class="flex-row gap-1">
                    {cue.actor ? <Badge label={cue.actor} tone="accent" /> : null}
                    {cue.style ? <Badge label={cue.style} /> : null}
                  </View>
                </View>
                <Text class="text-xs text-foreground">{cue.plainText.replace(/\n/g, " / ")}</Text>
              </View>
            ))}
          </View>
        ) : props.searchHits.length === 0 ? (
          <EmptyState message={`No subtitle cues matched "${props.searchQuery.trim()}".`} />
        ) : (
          <View class="gap-1.5 pt-1">
            {props.searchHits.map((hit) => (
              <View class="rounded-lg border border-emerald-500/35 bg-emerald-500/10 p-2.5 gap-1">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-[11px] font-semibold text-emerald-600">
                    {`Cue #${hit.cue.index} · ${formatMsClock(hit.cue.startMs)} --> ${formatMsClock(hit.cue.endMs)}`}
                  </Text>
                  <Badge label={`span ${hit.matchStart}..${hit.matchEnd}`} tone="good" />
                </View>
                <Text class="text-xs text-foreground">
                  {`${hit.cue.actor ? `[${hit.cue.actor}] ` : ""}${hit.cue.plainText.replace(/\n/g, " / ")}`}
                </Text>
              </View>
            ))}
          </View>
        )}
      </SectionCard>
    </View>
  );
}

function MpvDeckTab(props: { probe: LibmpvProbeResult }) {
  const p = props.probe;

  return (
    <View class="gap-3">
      <SectionCard
        title="libmpv Dynamic Runtime Probe"
        subtitle="Runtime shared-library discovery via libloading (zero compile-time C linking)"
        badge={p.available ? "Available" : "Not Installed"}
        badgeTone={p.available ? "good" : "warn"}
      >
        <KeyValueRow label="Runtime Status" value={p.available ? "Loaded & Verified" : "Unavailable on Host"} />
        <KeyValueRow label="Library Path / SONAME" value={formatOptional(p.libraryPath)} />
        <KeyValueRow label="Client API Version" value={formatOptional(p.clientApiVersion)} />
        <KeyValueRow label="Host Platform" value={`${platform.os} (${platform.desktop ? "desktop" : "mobile/web"})`} />
        {p.error ? <KeyValueRow label="Probe Diagnostic" value={p.error} /> : null}
      </SectionCard>

      <View class="flex-row flex-wrap gap-3">
        <View class="min-w-[260px] flex-1">
          <SectionCard
            title="Playback & Transport Capabilities"
            subtitle="MpvPlayer API surface available when libmpv is present"
            badge="Transport"
            badgeTone="accent"
          >
            <KeyValueRow label="Media Loading" value="loadFile (fs.read) · loadUrl (network)" />
            <KeyValueRow label="Playback Controls" value="play · pause · togglePause · stop" />
            <KeyValueRow label="Precision Seek" value="absolute · relative · percent · frameStep" />
            <KeyValueRow label="Audio & Timing" value="setSpeed · setVolume · setMute · setLoop" />
          </SectionCard>
        </View>

        <View class="min-w-[260px] flex-1">
          <SectionCard
            title="Tracks, Shaders & Sandbox Policy"
            subtitle="NSH capability boundaries enforced on every native call"
            badge="Sandboxed"
            badgeTone="good"
          >
            <KeyValueRow label="Tracks & Chapters" value="listTracks · selectAudio/Sub · seekChapter" />
            <KeyValueRow label="Shaders & Capture" value="setGlslShaders · clearGlslShaders · takeScreenshot" />
            <KeyValueRow label="Filesystem Grants" value="Canonicalized path & symlink escape protection" />
            <KeyValueRow label="Network Grants" value="Scheme allowlist + host/socket capability check" />
          </SectionCard>
        </View>
      </View>
    </View>
  );
}

function App() {
  const probe = Mpv.probeLibmpv();
  const fixture = loadFixtureMetadata();

  const activeTab = signal<TabId>("metadata");
  const targetFormat = signal<SubtitleFormat>("srt");
  const offsetMs = signal<number>(0);
  const fpsScale = signal<number>(1.0);
  const timelineMs = signal<number>(2000);
  const searchQuery = signal<string>("");

  const shifted = computed(() => Mpv.shiftSubtitles(SAMPLE_ASS, offsetMs(), fpsScale()));
  const converted = computed(() => Mpv.convertSubtitles(shifted().content, targetFormat()));
  const activeCues = computed<SubtitleCue[]>(() =>
    Mpv.activeCuesAt(shifted().content, timelineMs()),
  );
  const searchHits = computed<SubtitleSearchMatch[]>(() => {
    const q = searchQuery().trim();
    if (q.length === 0) {
      return [];
    }
    return Mpv.searchSubtitles(shifted().content, q);
  });

  const isCompact = computed(() => windowSize().width < (platform.desktop ? 720 : 900));

  const tabs = (): Array<{ id: TabId; label: string; count?: string }> => [
    {
      id: "metadata",
      label: "Metadata & Cover Art",
      count: fixture.meta ? fixture.meta.format : "None",
    },
    {
      id: "subtitles",
      label: "Subtitle Converter",
      count: targetFormat().toUpperCase(),
    },
    {
      id: "timeline",
      label: "Timeline & Search",
      count: `${shifted().document.cueCount} cues`,
    },
    {
      id: "mpv_deck",
      label: "MPV Control Deck",
      count: probe.available ? `v${probe.clientApiVersion ?? "?"}` : "Pure Rust",
    },
  ];

  const renderTabContent = () => {
    const tab = activeTab();
    switch (tab) {
      case "metadata":
        return <MetadataTab meta={fixture.meta} cover={fixture.cover} />;
      case "subtitles":
        return (
          <SubtitlesTab
            targetFormat={targetFormat()}
            offsetMs={offsetMs()}
            fpsScale={fpsScale()}
            shifted={shifted()}
            converted={converted()}
            onSelectFormat={(fmt) => targetFormat.set(fmt)}
            onAdjustOffset={(delta) => offsetMs.set(offsetMs() + delta)}
            onResetOffset={() => offsetMs.set(0)}
            onToggleFpsScale={() =>
              fpsScale.set(Math.abs(fpsScale() - 1.0) < 1e-6 ? FPS_23976_TO_25 : 1.0)
            }
          />
        );
      case "timeline":
        return (
          <TimelineSearchTab
            shifted={shifted()}
            timelineMs={timelineMs()}
            activeCues={activeCues()}
            searchQuery={searchQuery()}
            searchHits={searchHits()}
            onSetTimeline={(ms) => timelineMs.set(ms)}
            onSearchChange={(q) => searchQuery.set(q)}
          />
        );
      case "mpv_deck":
        return <MpvDeckTab probe={probe} />;
    }
  };

  const renderKpiStrip = () => {
    const m = fixture.meta;
    const s = shifted();
    return (
      <View class="flex-row flex-wrap gap-3">
        <KpiCard
          title="Audio Format"
          value={m ? m.format : "Subtitle Only"}
          subtitle={
            m
              ? `${m.title ?? "Untitled"} — ${m.artist ?? "Unknown Artist"}`
              : "Stage sample.mp3 in pluginDir"
          }
          badge={fixture.cover ? `${fixture.cover.byteLength} B Art` : "No Art"}
          badgeTone={fixture.cover ? "good" : "neutral"}
        />
        <KpiCard
          title="Duration & Sample Rate"
          value={m ? `${m.sampleRateHz ?? 0} Hz` : "N/A"}
          subtitle={
            m
              ? `${formatMsClock(m.durationMs)} · ${m.channels ?? 0} ch · ${m.audioBitrateKbps ?? 0} kbps`
              : "Pure-Rust lofty telemetry"
          }
          badge={m ? `${m.durationMs}ms` : "Idle"}
          badgeTone="accent"
        />
        <KpiCard
          title="Subtitle Cues"
          value={`${s.document.cueCount} Cues`}
          subtitle={`Span ${formatMsClock(s.document.durationMs)} · Offset ${offsetMs()}ms`}
          badge={targetFormat().toUpperCase()}
          badgeTone="accent"
        />
        <KpiCard
          title="libmpv Runtime"
          value={probe.available ? `API ${probe.clientApiVersion ?? "?"}` : "Pure Rust"}
          subtitle={
            probe.available
              ? `${probe.libraryPath ?? "system libmpv"}`
              : "libmpv absent · lofty & subtitles active"
          }
          badge={probe.available ? "Ready" : "Optional"}
          badgeTone={probe.available ? "good" : "warn"}
        />
      </View>
    );
  };

  return (
    <View class="flex-1 bg-background">
      <View class="border-b border-border bg-card px-5 py-3.5 gap-2">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="gap-0.5 flex-1 min-w-[220px]">
            <Text class="text-lg font-semibold text-foreground">MPV Media Studio</Text>
            <Text class="text-xs text-muted-foreground">
              {probe.available
                ? `libmpv ready (${probe.libraryPath ?? "system"} · API ${probe.clientApiVersion ?? "?"}) · lofty metadata & subtitle workbench`
                : "Pure-Rust lofty metadata & SRT/WebVTT/ASS subtitle workbench (libmpv optional)"}
            </Text>
          </View>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <Badge
              label={probe.available ? "libmpv: Available" : "libmpv: Not Installed"}
              tone={probe.available ? "good" : "warn"}
            />
            <Badge label={`Output: ${targetFormat().toUpperCase()}`} tone="accent" />
          </View>
        </View>
      </View>

      {isCompact() ? (
        <View class="flex-1">
          <View class="border-b border-border bg-card/60 px-4 py-2">
            <View class="flex-row flex-wrap gap-1.5">
              {tabs().map((tab) => (
                <NavItem
                  label={tab.label}
                  count={tab.count}
                  active={activeTab() === tab.id}
                  compact
                  onPress={() => activeTab.set(tab.id)}
                />
              ))}
            </View>
          </View>
          <Scroll class="flex-1">
            <View class="p-4 gap-4 pb-[env(safe-area-inset-bottom)]">
              {renderKpiStrip()}
              {renderTabContent()}
            </View>
          </Scroll>
        </View>
      ) : (
        <View class="flex-1 flex-row">
          <View class="w-60 border-r border-border bg-card/50 p-3 gap-1.5">
            <Text class="px-2 pb-1 text-[11px] font-semibold text-muted-foreground">
              MEDIA STUDIO
            </Text>
            {tabs().map((tab) => (
              <NavItem
                label={tab.label}
                count={tab.count}
                active={activeTab() === tab.id}
                compact={false}
                onPress={() => activeTab.set(tab.id)}
              />
            ))}
          </View>
          <Scroll class="flex-1">
            <View class="p-5 gap-4">
              {renderKpiStrip()}
              {renderTabContent()}
            </View>
          </Scroll>
        </View>
      )}
    </View>
  );
}

mount(() => (
  <Window id="main" title="nsh-mpv Media Studio" width={1040} height={740}>
    {App}
  </Window>
));

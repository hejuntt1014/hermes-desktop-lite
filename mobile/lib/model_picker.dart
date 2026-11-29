import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:material_ui/material_ui.dart';

import 'mobile_locale.dart';
import 'gateway.dart';
import 'model_preferences.dart';
import 'model_usage.dart';
import 'models.dart';
import 'ui_kit.dart';

String compactModelName(String id) {
  final match = RegExp(
    r'^(?:openai/)?gpt-(\d+(?:\.\d+)?)-(sol|astra|terra)(?:-\d+k)?$',
    caseSensitive: false,
  ).firstMatch(id);
  if (match == null) return id;
  final variant = match[2]!.toLowerCase();
  return '${match[1]} ${variant[0].toUpperCase()}${variant.substring(1)}';
}

const _compactEffort = {
  'none': '关闭',
  'minimal': '最低',
  'low': '轻度',
  'medium': '中等',
  'high': '高强度',
  'xhigh': '极高',
  'max': '最大',
  'ultra': '超强',
};

String speedUnavailableReason(bool running) =>
    running ? '回复结束后可调整速度' : '模型生效后可调整速度';

typedef ModelActivity = ({bool running, bool modelPending});

class ModelControl extends StatelessWidget {
  const ModelControl({
    super.key,
    this.model,
    this.effort,
    this.speed,
    this.status,
    this.deferred = false,
    this.onPressed,
  });
  final String? model, effort, speed, status;
  final bool deferred;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) {
    final palette = Theme.of(context).colorScheme;
    final title =
        (status == null ? null : context.tr(status!)) ??
        (model == null ? context.tr('选择模型') : compactModelName(model!));
    final detail = status != null
        ? null
        : [
            if (effort != null) _compactEffort[effort],
            if (speed == 'fast' || speed == 'ultrafast') speedLabels[speed],
          ].nonNulls.map(context.tr).join(' · ');
    return Tooltip(
      message: context.tr(deferred ? '设置将在下一轮回复时生效' : '模型与推理设置'),
      child: Semantics(
        label: model == null
            ? context.tr('选择模型')
            : context.strings.format("{model}模型设置", {"model": model!}),
        child: TextButton(
          onPressed: onPressed,
          style: TextButton.styleFrom(
            foregroundColor: palette.onSurface,
            padding: const EdgeInsets.symmetric(horizontal: 9),
            minimumSize: const Size(0, 44),
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(12),
            ),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: Text(
                  title,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
              if (detail?.isNotEmpty == true) ...[
                const SizedBox(width: 4),
                Flexible(
                  child: Text(
                    detail!,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 12,
                      color: palette.onSurfaceVariant,
                    ),
                  ),
                ),
              ],
              const SizedBox(width: 1),
              Icon(
                deferred ? Icons.schedule_rounded : Icons.expand_more_rounded,
                size: 14,
                color: palette.onSurfaceVariant.withValues(alpha: .82),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

typedef ModelPickerResult = ({
  ModelChoice? model,
  String? effort,
  String? speed,
  bool useProfileDefault,
  bool useProfileEffort,
});

class ModelPicker extends StatefulWidget {
  const ModelPicker({
    super.key,
    required this.gateway,
    required this.profile,
    this.runtime,
    this.selected,
    this.provider,
    this.effort,
    this.speed,
    this.activity,
    this.showReasoningFirst = false,
    this.hasDraftModel = false,
    this.hasDraftEffort = false,
  });
  final Gateway gateway;
  final String profile;
  final String? runtime, selected, provider, effort, speed;
  final ValueListenable<ModelActivity>? activity;
  final bool showReasoningFirst, hasDraftModel, hasDraftEffort;

  @override
  State<ModelPicker> createState() => _ModelPickerState();
}

enum _Section { models, reasoning }

enum _ModelAction { favorite, options }

class _ModelPickerState extends State<ModelPicker> {
  final search = TextEditingController();
  final scroll = ScrollController();
  ModelCatalog? catalog;
  late final preferences = ModelPreferences(widget.gateway, widget.profile);
  Map<String, ModelPreference> presets = {};
  ModelChoice? editing;
  late _Section section = widget.showReasoningFirst
      ? _Section.reasoning
      : _Section.models;
  bool loading = true, landscapeKeyboard = false;
  String query = '';
  String? error;
  Set<String>? sessionSpeedOptions;
  int speedOptionsRequest = 0;

  @override
  void initState() {
    super.initState();
    load(false);
    loadPreferences();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final compact =
        MediaQuery.orientationOf(context) == Orientation.landscape &&
        MediaQuery.viewInsetsOf(context).bottom > 0;
    if (compact && !landscapeKeyboard) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && landscapeKeyboard && scroll.hasClients) scroll.jumpTo(0);
      });
    }
    landscapeKeyboard = compact;
  }

  @override
  void dispose() {
    search.dispose();
    scroll.dispose();
    super.dispose();
  }

  Future<void> load(bool refresh) async {
    setState(() {
      loading = true;
      error = null;
    });
    if (widget.runtime case final runtime?
        when widget.activity?.value.modelPending != true) {
      unawaited(loadSpeedOptions(runtime));
    }
    try {
      final next = await ModelCatalog.load(
        widget.gateway,
        widget.profile,
        widget.runtime,
        refresh: refresh,
      );
      if (mounted) setState(() => catalog = next);
    } catch (e) {
      if (mounted) setState(() => error = e.toString());
    } finally {
      if (mounted) setState(() => loading = false);
    }
  }

  Future<void> loadSpeedOptions(String runtime) async {
    final request = ++speedOptionsRequest;
    try {
      final result = await widget.gateway.call('config.get', {
        'key': 'service_tier',
        'profile': widget.profile,
        'session_id': runtime,
      }, timeout: const Duration(seconds: 5));
      if (mounted &&
          request == speedOptionsRequest &&
          result['options'] is List) {
        setState(() {
          sessionSpeedOptions = (result['options'] as List)
              .map(normalizeModelSpeed)
              .nonNulls
              .toSet();
        });
      }
    } catch (error) {
      // The catalog remains usable when the session does not report tiers.
      if (error is! GatewayError && error is! TimeoutException) rethrow;
    }
  }

  ModelChoice? get current {
    final inventory = catalog;
    if (widget.selected == null) return inventory?.current;
    if (inventory == null) return null;
    final candidates = inventory.models.where(
      (model) => model.id == widget.selected,
    );
    final provider = widget.provider;
    if (provider?.isNotEmpty == true) {
      return candidates
          .where((model) => model.matches(widget.selected, provider))
          .firstOrNull;
    }
    if (inventory.current?.id == widget.selected) return inventory.current;
    return candidates.length == 1 ? candidates.first : null;
  }

  Future<void> loadPreferences() async {
    try {
      final saved = await preferences.read();
      if (mounted) setState(() => presets = saved);
    } catch (_) {
      // Model selection remains available if local storage is unavailable.
    }
  }

  ModelPreference preference(ModelChoice? model) => model == null
      ? noModelPreference
      : presets[ModelPreferences.keyFor(model)] ?? noModelPreference;

  Future<void> updatePreference(
    ModelChoice model,
    ModelPreference Function(ModelPreference) change,
  ) async {
    try {
      final next = await preferences.update(model, change);
      if (mounted) {
        setState(() => presets[ModelPreferences.keyFor(model)] = next);
      }
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(context.tr('无法保存模型偏好'))));
      }
    }
  }

  bool isCurrent(ModelChoice model, ModelChoice? chosen) =>
      model.id == (chosen?.id ?? widget.selected) &&
      model.provider == (chosen?.provider ?? widget.provider);

  void modelAction(ModelChoice model, _ModelAction action) {
    if (action == _ModelAction.favorite) {
      updatePreference(
        model,
        (saved) => (
          favorite: !saved.favorite,
          effort: saved.effort,
          speed: saved.speed,
        ),
      );
      return;
    }
    selectSection(
      _Section.reasoning,
      model: isCurrent(model, current) ? null : model,
    );
  }

  void selectSection(_Section next, {ModelChoice? model}) {
    FocusManager.instance.primaryFocus?.unfocus();
    if (scroll.hasClients) scroll.jumpTo(0);
    setState(() {
      editing = model;
      section = next;
    });
  }

  void pick({
    ModelChoice? model,
    String? effort,
    String? speed,
    bool useProfileDefault = false,
    bool useProfileEffort = false,
  }) {
    final saved = preference(model);
    Navigator.pop<ModelPickerResult>(context, (
      model: useProfileDefault ? catalog?.current : model,
      effort: model == null ? effort : model.supportedEffort(saved.effort),
      speed: model == null ? speed : model.supportedSpeed(saved.speed),
      useProfileDefault: useProfileDefault,
      useProfileEffort: useProfileEffort,
    ));
  }

  void setOption({String? effort, String? speed}) {
    final target = editing;
    if (target == null) {
      pick(effort: effort, speed: speed);
      return;
    }
    updatePreference(
      target,
      (saved) => (
        favorite: saved.favorite,
        effort: effort ?? saved.effort,
        speed: speed ?? saved.speed,
      ),
    );
  }

  bool matchesSearch(ModelChoice model, List<String> terms) {
    final keywords =
        '${model.id} ${compactModelName(model.id)} ${model.providerName} ${model.provider}'
            .toLowerCase();
    return terms.every(keywords.contains);
  }

  void submitSearch(String text) {
    final value = text.trim().toLowerCase();
    final models = catalog?.models;
    if (value.isEmpty || models == null) return;
    final terms = value.split(RegExp(r'\s+'));
    final match = models
        .where((model) => model.available && matchesSearch(model, terms))
        .take(2)
        .toList();
    if (match.length == 1) pick(model: match.single);
  }

  String effortLabel(String effort) =>
      context.tr(_compactEffort[effort] ?? effortLabels[effort] ?? effort);

  String summary(ModelChoice? chosen) => [
    if ((chosen?.id ?? widget.selected) case final id?) compactModelName(id),
    if (widget.effort case final effort?) effortLabel(effort),
    if (widget.speed case final speed? when speed != 'normal')
      context.tr(speedLabels[speed] ?? speed),
  ].join(' · ');

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final chosen = current;
    final configured = editing ?? chosen;
    final canReason = configured?.reasoning != false;
    final sessionOptions = editing == null ? sessionSpeedOptions : null;
    final selectedSpeed =
        (editing == null ? widget.speed : preference(editing).speed) ??
        'normal';
    final offersFast =
        sessionOptions?.contains('fast') ?? configured?.fast == true;
    final offersUltrafast =
        sessionOptions?.contains('ultrafast') ?? configured?.ultrafast == true;
    final hasSpeed = offersFast || offersUltrafast || selectedSpeed != 'normal';
    final tunable = canReason || hasSpeed;
    final showReasoning = section == _Section.reasoning && tunable;
    final listHeight = math.min(520.0, MediaQuery.sizeOf(context).height * .6);
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: GlassSheetFrame(
        title: landscapeKeyboard ? null : context.tr('模型设置'),
        subtitle: summary(chosen),
        actions: [
          if (catalog?.codex == true)
            IconButton(
              tooltip: context.tr("Codex 订阅额度"),
              onPressed: () => Navigator.of(context).push<void>(
                MaterialPageRoute(
                  builder: (_) => CodexUsagePage(
                    gateway: widget.gateway,
                    profile: widget.profile,
                  ),
                ),
              ),
              icon: const Icon(Icons.insights_outlined, size: 20),
              color: colors.onSurfaceVariant,
            ),
          if (!showReasoning)
            IconButton(
              tooltip: context.tr('刷新模型'),
              onPressed: loading ? null : () => load(true),
              icon: const Icon(Icons.refresh_rounded, size: 20),
              color: colors.onSurfaceVariant,
            ),
        ],
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (tunable && !landscapeKeyboard)
              Padding(
                padding: const EdgeInsets.only(bottom: 10),
                child: _SegmentedTabs(
                  labels: [context.tr('模型'), context.tr('推理与速度')],
                  index: showReasoning ? 1 : 0,
                  onChanged: (index) => selectSection(_Section.values[index]),
                ),
              ),
            Flexible(
              child: AnimatedSize(
                duration: const Duration(milliseconds: 200),
                curve: Curves.easeOutCubic,
                alignment: Alignment.topCenter,
                child: showReasoning
                    ? reasoningBody(
                        canReason: canReason,
                        canDisable: configured?.canDisableReasoning != false,
                        hasSpeed: hasSpeed,
                        offersFast: offersFast,
                        offersUltrafast: offersUltrafast,
                        selectedSpeed: selectedSpeed,
                      )
                    : SizedBox(height: listHeight, child: modelsBody(chosen)),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget modelsBody(ModelChoice? chosen) {
    final colors = Theme.of(context).colorScheme;
    final favorites = <ModelChoice>[];
    final groups = <String, List<ModelChoice>>{};
    final terms = query.split(RegExp(r'\s+'));
    for (final entry in catalog?.models ?? const <ModelChoice>[]) {
      if (!matchesSearch(entry, terms)) continue;
      if (preference(entry).favorite) {
        favorites.add(entry);
      } else {
        groups.putIfAbsent(entry.provider, () => []).add(entry);
      }
    }
    final sections = [
      if (favorites.isNotEmpty) (context.tr('收藏'), favorites),
      for (final models in groups.values) (models.first.providerName, models),
    ];
    final border = OutlineInputBorder(
      borderRadius: BorderRadius.circular(14),
      borderSide: BorderSide.none,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TextField(
          key: const ValueKey('model-search'),
          controller: search,
          textInputAction: TextInputAction.search,
          onSubmitted: submitSearch,
          onChanged: (text) =>
              setState(() => query = text.trim().toLowerCase()),
          style: const TextStyle(fontSize: 15),
          decoration: InputDecoration(
            hintText: context.tr('搜索模型或提供商'),
            isDense: true,
            filled: true,
            fillColor: glassGroupColor(context),
            contentPadding: const EdgeInsets.symmetric(vertical: 11),
            border: border,
            enabledBorder: border,
            focusedBorder: border,
            prefixIcon: const Icon(Icons.search_rounded, size: 20),
            suffixIcon: search.text.isEmpty
                ? null
                : IconButton(
                    tooltip: context.tr('清空搜索'),
                    icon: const Icon(Icons.close_rounded, size: 17),
                    onPressed: () {
                      search.clear();
                      setState(() => query = '');
                    },
                  ),
          ),
        ),
        if (loading)
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 8, 14, 0),
            child: ClipRRect(
              borderRadius: BorderRadius.circular(1),
              child: const LinearProgressIndicator(minHeight: 2),
            ),
          ),
        if (error != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(10, 8, 10, 0),
            child: Text(
              context.tr(error!),
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(color: colors.error, fontSize: 13),
            ),
          ),
        Expanded(
          child: sections.isEmpty
              ? (error != null
                    ? const SizedBox.shrink()
                    : glassSheetMessage(
                        context,
                        context.tr(loading ? '正在读取模型…' : '没有找到模型'),
                      ))
              : ListView.builder(
                  controller: scroll,
                  keyboardDismissBehavior:
                      ScrollViewKeyboardDismissBehavior.onDrag,
                  padding: const EdgeInsets.only(top: 2),
                  itemCount:
                      sections.length +
                      (widget.hasDraftModel && query.isEmpty ? 1 : 0),
                  itemBuilder: (context, index) {
                    if (widget.hasDraftModel && query.isEmpty) {
                      if (index == 0) {
                        return Padding(
                          padding: const EdgeInsets.only(top: 8),
                          child: GlassGroup(
                            children: [
                              GlassListRow(
                                icon: Icons.restart_alt_rounded,
                                title: context.tr('使用档案默认模型'),
                                onTap: () => pick(useProfileDefault: true),
                              ),
                            ],
                          ),
                        );
                      }
                      index--;
                    }
                    final (heading, models) = sections[index];
                    return Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        _PickerHeading(heading),
                        GlassGroup(
                          children: [
                            for (final model in models)
                              _ModelRow(
                                key: ValueKey(ModelPreferences.keyFor(model)),
                                model: model,
                                selected: isCurrent(model, chosen),
                                favorite: preference(model).favorite,
                                showProvider: preference(model).favorite,
                                onAction: (action) =>
                                    modelAction(model, action),
                                onTap: model.available
                                    ? () => pick(model: model)
                                    : null,
                              ),
                          ],
                        ),
                      ],
                    );
                  },
                ),
        ),
      ],
    );
  }

  Widget reasoningBody({
    required bool canReason,
    required bool canDisable,
    required bool hasSpeed,
    required bool offersFast,
    required bool offersUltrafast,
    required String selectedSpeed,
  }) {
    final preset = preference(editing);
    final effort = editing == null ? widget.effort : preset.effort;
    final levels = effortLabels.keys
        .where((level) => canDisable || level != 'none')
        .toList();
    final speeds = [
      for (final speed in speedLabels.keys)
        if (speed == 'normal' ||
            speed == selectedSpeed ||
            speed == 'fast' && offersFast ||
            speed == 'ultrafast' && offersUltrafast)
          speed,
    ];
    final footer = [
      if (editing == null && widget.hasDraftEffort && canReason)
        GlassListRow(
          icon: Icons.restart_alt_rounded,
          title: context.tr('使用档案默认推理'),
          onTap: () => pick(useProfileEffort: true),
        ),
      if (editing case final target?
          when preset.effort != null || preset.speed != null)
        GlassListRow(
          icon: Icons.layers_clear_outlined,
          title: context.tr('清除模型偏好'),
          onTap: () => updatePreference(
            target,
            (saved) => (favorite: saved.favorite, effort: null, speed: null),
          ),
        ),
    ];
    return SingleChildScrollView(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (editing case final target?)
            Padding(
              padding: const EdgeInsets.fromLTRB(10, 0, 10, 10),
              child: Text(
                compactModelName(target.id),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  fontSize: 15,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          if (canReason)
            _EffortSlider(
              key: ValueKey(
                editing == null ? null : ModelPreferences.keyFor(editing!),
              ),
              levels: levels,
              selected: levels.contains(effort) ? effort : null,
              label: effortLabel,
              onApply: (level) => setOption(effort: level),
            ),
          if (hasSpeed) ...[
            if (canReason) const SizedBox(height: 8),
            speedCard(
              speeds: speeds,
              selected: selectedSpeed,
              activity: editing == null ? widget.activity : null,
            ),
          ],
          if (footer.isNotEmpty) ...[
            const SizedBox(height: 8),
            GlassGroup(children: footer),
          ],
        ],
      ),
    );
  }

  Widget speedCard({
    required List<String> speeds,
    required String selected,
    required ValueListenable<ModelActivity>? activity,
  }) {
    Widget card(ModelActivity activity) {
      final enabled = !activity.running && !activity.modelPending;
      return _OptionCard(
        title: context.tr('响应速度'),
        note: enabled
            ? null
            : context.tr(speedUnavailableReason(activity.running)),
        child: _ChoiceGrid(
          semanticLabel: context.tr('响应速度'),
          columns: speeds.length,
          options: [
            for (final speed in speeds)
              (speed, context.tr(speedLabels[speed]!)),
          ],
          selected: selected,
          onSelected: enabled ? (speed) => setOption(speed: speed) : null,
        ),
      );
    }

    if (activity == null) return card((running: false, modelPending: false));
    return ValueListenableBuilder(
      valueListenable: activity,
      builder: (context, value, _) => card(value),
    );
  }
}

/// Pill segmented control with a sliding thumb.
class _SegmentedTabs extends StatelessWidget {
  const _SegmentedTabs({
    required this.labels,
    required this.index,
    required this.onChanged,
  });

  final List<String> labels;
  final int index;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final dark = theme.brightness == Brightness.dark;
    return Container(
      height: 38,
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        color: glassGroupColor(context),
        borderRadius: BorderRadius.circular(19),
      ),
      child: LayoutBuilder(
        builder: (context, box) {
          final width = box.maxWidth / labels.length;
          return Stack(
            children: [
              AnimatedPositioned(
                duration: const Duration(milliseconds: 220),
                curve: Curves.easeOutCubic,
                left: width * index,
                top: 0,
                bottom: 0,
                width: width,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: dark
                        ? Colors.white.withValues(alpha: .14)
                        : Colors.white,
                    borderRadius: BorderRadius.circular(16),
                    boxShadow: [
                      BoxShadow(
                        color: Colors.black.withValues(alpha: dark ? .3 : .08),
                        blurRadius: 6,
                        offset: const Offset(0, 1),
                      ),
                    ],
                  ),
                ),
              ),
              Row(
                children: [
                  for (final (i, label) in labels.indexed)
                    Expanded(
                      child: Semantics(
                        button: true,
                        selected: i == index,
                        child: GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onTap: () => onChanged(i),
                          child: Center(
                            child: AnimatedDefaultTextStyle(
                              duration: const Duration(milliseconds: 160),
                              style: TextStyle(
                                fontSize: 13.5,
                                fontWeight: i == index
                                    ? FontWeight.w700
                                    : FontWeight.w500,
                                color: i == index
                                    ? colors.onSurface
                                    : colors.onSurfaceVariant,
                              ),
                              child: Text(label),
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ],
          );
        },
      ),
    );
  }
}

/// Rounded card holding one setting: its title, an optional note on the
/// right, and the choices below.
class _OptionCard extends StatelessWidget {
  const _OptionCard({
    required this.title,
    required this.child,
    this.note,
    this.trailing,
  });

  final String title;
  final String? note;
  final Widget child;

  /// Shown on the right of the title when there is no [note].
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final detail = note;
    return Material(
      color: glassGroupColor(context),
      borderRadius: BorderRadius.circular(20),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Text(
                  title,
                  style: const TextStyle(
                    fontSize: 14.5,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(width: 8),
                if (detail != null)
                  Expanded(
                    child: Text(
                      detail,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.end,
                      style: TextStyle(
                        fontSize: 12.5,
                        color: colors.onSurfaceVariant,
                      ),
                    ),
                  )
                else if (trailing != null) ...[
                  const Spacer(),
                  trailing!,
                ],
              ],
            ),
            const SizedBox(height: 11),
            child,
          ],
        ),
      ),
    );
  }
}

/// Reasoning effort as a stepped monochrome slider. Dragging only previews;
/// the 应用 pill that appears beside the value commits it.
class _EffortSlider extends StatefulWidget {
  const _EffortSlider({
    super.key,
    required this.levels,
    required this.selected,
    required this.label,
    required this.onApply,
  });

  final List<String> levels;
  final String? selected;
  final String Function(String level) label;
  final ValueChanged<String> onApply;

  @override
  State<_EffortSlider> createState() => _EffortSliderState();
}

class _EffortSliderState extends State<_EffortSlider> {
  String? preview;

  @override
  void didUpdateWidget(covariant _EffortSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.selected != widget.selected) preview = null;
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final dark = theme.brightness == Brightness.dark;
    final levels = widget.levels;
    final changed = levels.contains(preview) ? preview : null;
    final current = changed ?? widget.selected ?? 'medium';
    final canApply = changed != null && changed != widget.selected;
    final value = changed == null && widget.selected == null
        ? context.tr('跟随默认')
        : widget.label(current);
    final hint = TextStyle(fontSize: 11.5, color: colors.onSurfaceVariant);
    return _OptionCard(
      title: context.tr('推理强度'),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          AnimatedSwitcher(
            duration: const Duration(milliseconds: 150),
            child: Text(
              value,
              key: ValueKey(value),
              style: TextStyle(
                fontSize: 13.5,
                fontWeight: FontWeight.w700,
                color: canApply ? colors.onSurface : colors.onSurfaceVariant,
              ),
            ),
          ),
          AnimatedSize(
            duration: const Duration(milliseconds: 180),
            curve: Curves.easeOutCubic,
            child: canApply
                ? Padding(
                    padding: const EdgeInsets.only(left: 8),
                    child: Material(
                      color: colors.onSurface,
                      borderRadius: BorderRadius.circular(13),
                      clipBehavior: Clip.antiAlias,
                      child: InkWell(
                        onTap: () => widget.onApply(changed),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 12,
                            vertical: 5,
                          ),
                          child: Text(
                            context.tr('应用'),
                            style: TextStyle(
                              fontSize: 12.5,
                              fontWeight: FontWeight.w700,
                              color: colors.surface,
                            ),
                          ),
                        ),
                      ),
                    ),
                  )
                : const SizedBox(height: 26),
          ),
        ],
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SliderTheme(
            data: SliderTheme.of(context).copyWith(
              trackHeight: 6,
              trackShape: const RoundedRectSliderTrackShape(),
              activeTrackColor: colors.onSurface,
              inactiveTrackColor: colors.onSurface.withValues(
                alpha: dark ? .16 : .1,
              ),
              activeTickMarkColor: colors.surface.withValues(alpha: .7),
              inactiveTickMarkColor: colors.onSurface.withValues(alpha: .28),
              tickMarkShape: const RoundSliderTickMarkShape(
                tickMarkRadius: 1.6,
              ),
              thumbColor: dark ? colors.onSurface : Colors.white,
              thumbShape: const RoundSliderThumbShape(
                enabledThumbRadius: 11,
                elevation: 2.5,
                pressedElevation: 4,
              ),
              overlayColor: colors.onSurface.withValues(alpha: .06),
              overlayShape: const RoundSliderOverlayShape(overlayRadius: 20),
              showValueIndicator: ShowValueIndicator.never,
            ),
            child: Semantics(
              label: context.tr('推理强度'),
              child: Slider(
                value: levels.indexOf(current).toDouble(),
                max: (levels.length - 1).toDouble(),
                divisions: levels.length - 1,
                semanticFormatterCallback: (value) =>
                    widget.label(levels[value.round()]),
                onChanged: (value) =>
                    setState(() => preview = levels[value.round()]),
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10),
            child: Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: [
                Text(widget.label(levels.first), style: hint),
                Text(widget.label(levels.last), style: hint),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// Equal-width chips in rows of [columns]; the selected one is filled.
class _ChoiceGrid extends StatelessWidget {
  const _ChoiceGrid({
    required this.semanticLabel,
    required this.columns,
    required this.options,
    required this.selected,
    required this.onSelected,
  });

  final String semanticLabel;
  final int columns;
  final List<(String, String)> options;
  final String? selected;
  final ValueChanged<String>? onSelected;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final dark = theme.brightness == Brightness.dark;
    const gap = 6.0;
    return Semantics(
      label: semanticLabel,
      container: true,
      child: LayoutBuilder(
        builder: (context, box) {
          final width = (box.maxWidth - gap * (columns - 1)) / columns;
          return Wrap(
            spacing: gap,
            runSpacing: gap,
            children: [
              for (final (value, label) in options)
                SizedBox(
                  width: width,
                  height: 38,
                  child: _Choice(
                    label: label,
                    selected: value == selected,
                    idle: dark
                        ? Colors.white.withValues(alpha: .06)
                        : Colors.white.withValues(alpha: .85),
                    colors: colors,
                    onTap: onSelected == null || value == selected
                        ? null
                        : () => onSelected!(value),
                    enabled: onSelected != null,
                  ),
                ),
            ],
          );
        },
      ),
    );
  }
}

class _Choice extends StatelessWidget {
  const _Choice({
    required this.label,
    required this.selected,
    required this.idle,
    required this.colors,
    required this.onTap,
    required this.enabled,
  });

  final String label;
  final bool selected, enabled;
  final Color idle;
  final ColorScheme colors;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final foreground = selected
        ? colors.surface
        : enabled
        ? colors.onSurface
        : colors.onSurface.withValues(alpha: .35);
    return Semantics(
      button: true,
      selected: selected,
      child: Material(
        color: selected ? colors.onSurface : idle,
        borderRadius: BorderRadius.circular(12),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: onTap,
          child: Center(
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontSize: 13,
                fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
                color: foreground,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _PickerHeading extends StatelessWidget {
  const _PickerHeading(this.title);
  final String title;
  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(12, 14, 12, 6),
    child: Text(
      title,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(
        fontSize: 12,
        fontWeight: FontWeight.w600,
        color: Theme.of(context).colorScheme.onSurfaceVariant,
      ),
    ),
  );
}

class _ModelRow extends StatelessWidget {
  const _ModelRow({
    super.key,
    required this.model,
    required this.selected,
    required this.favorite,
    required this.showProvider,
    required this.onTap,
    required this.onAction,
  });
  final ModelChoice model;
  final bool selected, favorite, showProvider;
  final VoidCallback? onTap;
  final ValueChanged<_ModelAction> onAction;

  Future<void> openMenu(BuildContext anchor) async {
    final action = await showGlassMenu<_ModelAction>(
      anchor,
      anchor: globalRectOf(anchor),
      width: 200,
      items: [
        GlassMenuItem(
          value: _ModelAction.favorite,
          icon: favorite ? Icons.star_outline_rounded : Icons.star_rounded,
          label: anchor.tr(favorite ? '取消收藏' : '收藏模型'),
        ),
        if (model.reasoning != false || model.fast || model.ultrafast)
          GlassMenuItem(
            value: _ModelAction.options,
            icon: Icons.tune_rounded,
            label: anchor.tr('推理与速度'),
          ),
      ],
    );
    if (action != null) onAction(action);
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final enabled = onTap != null;
    final short = compactModelName(model.id);
    final caption = [
      if (short != model.id) model.id,
      if (showProvider) model.providerName,
      if (!model.available) context.tr('不可用'),
    ].join(' · ');
    return Semantics(
      selected: selected,
      child: InkWell(
        onTap: onTap,
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 52),
          child: Padding(
            padding: const EdgeInsetsDirectional.fromSTEB(16, 7, 2, 7),
            child: Row(
              children: [
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        short,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 15,
                          fontWeight: selected
                              ? FontWeight.w700
                              : FontWeight.w500,
                          color: enabled
                              ? colors.onSurface
                              : colors.onSurface.withValues(alpha: .38),
                        ),
                      ),
                      if (caption.isNotEmpty)
                        Padding(
                          padding: const EdgeInsets.only(top: 2),
                          child: Text(
                            caption,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontSize: 12,
                              color: colors.onSurfaceVariant,
                            ),
                          ),
                        ),
                    ],
                  ),
                ),
                if (selected)
                  Icon(Icons.check_rounded, color: colors.onSurface, size: 20),
                Builder(
                  builder: (anchor) => IconButton(
                    tooltip: context.strings.format("{short} 选项", {
                      "short": short,
                    }),
                    onPressed: () => openMenu(anchor),
                    icon: Icon(
                      favorite ? Icons.star_rounded : Icons.more_horiz_rounded,
                      size: 20,
                      color: favorite
                          ? colors.onSurface
                          : colors.onSurfaceVariant,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

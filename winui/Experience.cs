using System.Text;
using System.Text.Json;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Transcript(string Raw, string Reviewed, int Words, int Changes, bool Manual, bool Dirty);
    private sealed record Rules(bool Technical, string Entries);
    private sealed record SavedRules(Rules Rules, int Count);
    private sealed record VoiceSetup(Transcript Document, SavedRules Settings, string[][] Technical, string[] Formats, string? Warning);
    private sealed record Recognizer(string Name, string Language);
    private sealed record SelectedFile(string Path, bool Wave, ulong Ticket, long Duration, int Words, string? Sample);
    private sealed record InputStatus(bool Running, bool Microphone, bool Started, bool Stopping, int Elapsed,
        int Phrases, int Rejected, int Level, string? Interim, string? Hint, Transcript? Document, string? Error);

    private readonly List<ContentControl> _voicePages = [];
    private readonly TextBlock _inputTitle = Label("Microphone off");
    private readonly TextBlock _inputInfo = Caption("Opening local vocabulary…");
    private readonly TextBlock _interim = Caption("");
    private readonly TextBlock _inputHint = Note("");
    private readonly ProgressBar _level = new() { Maximum = 100, Visibility = Visibility.Collapsed };
    private readonly ComboBox _language = new()
    {
        Header = "Microsoft desktop speech language", PlaceholderText = "Check for installed languages",
        HorizontalAlignment = HorizontalAlignment.Stretch
    };
    private readonly TextBlock _languageInfo = Note("Check languages to list local recognizers. This does not open a microphone or download anything.");
    private readonly StackPanel _fileReview = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly TextBox _plain = Multiline("Type or paste text", 102);
    private readonly TextBlock _plainStatus = Note("");
    private readonly TextBlock _recent = new() { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private readonly TextBlock _summary = Caption("No input yet");
    private readonly TextBox _original = Multiline("Original input", 336, true);
    private readonly TextBox _review = Multiline("Corrected · editable", 336);
    private readonly TextBlock _edits = Note("");
    private readonly TextBox _rules = Multiline("Personal corrections", 124);
    private readonly TextBox _heard = new() { Header = "Heard phrase", MaxLength = 128 };
    private readonly TextBox _replacement = new() { Header = "Replace with", MaxLength = 256 };
    private readonly CheckBox _technical = new() { Content = "Use built-in technical terms" };
    private readonly TextBlock _terms = Note("");
    private readonly TextBlock _ruleStatus = Caption("");
    private readonly TextBlock _trialResult = Note("");
    private readonly TextBox _trial = new() { PlaceholderText = "Type a phrase to test; not added to your transcript.", MaxLength = 512 };
    private readonly DispatcherTimer _trialTimer = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly ComboBox _format = new() { MinWidth = 164 };
    private readonly TextBox _exact = Multiline("Exact output", 245, true);
    private readonly TextBlock _characters = Caption("");
    private readonly TextBox _filename = new() { Text = "Transcript", MaxLength = 160 };
    private readonly DispatcherTimer _speechTimer = new() { Interval = TimeSpan.FromMilliseconds(170) };
    private Button? _stopVoice, _retryVoice;
    private Transcript? _document;
    private SavedRules? _activeRules;
    private SelectedFile? _selectedFile;
    private string? _rendered, _renderedFormat;
    private string _sourceLabel = "";
    private bool _voiceBusy, _running, _microphone, _readingInput, _requestStop;
    private int _voicePage;

    private bool Modified => _document != null && Lines(_review.Text) != _document.Reviewed;
    private Rules Draft => new(_technical.IsChecked == true, Lines(_rules.Text));
    private bool RulesModified => _activeRules != null && _activeRules.Rules != Draft;
    private bool Minimized => AppWindow.Presenter is OverlappedPresenter { State: OverlappedPresenterState.Minimized };
    private static string Lines(string text) => text.Replace("\r\n", "\n").Replace('\r', '\n');

    private static TextBlock Note(string text)
    {
        var value = Caption(text);
        value.TextWrapping = TextWrapping.Wrap;
        value.TextTrimming = TextTrimming.None;
        return value;
    }

    private static TextBox Multiline(string header, double height, bool readOnly = false)
    {
        var value = new TextBox
        {
            Header = header, Height = height, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            IsReadOnly = readOnly, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false
        };
        ScrollViewer.SetVerticalScrollBarVisibility(value, ScrollBarVisibility.Auto);
        return value;
    }

    private static StackPanel Column(params UIElement[] children)
    {
        var panel = new StackPanel { Spacing = 10 };
        foreach (var item in children) panel.Children.Add(item);
        return panel;
    }

    private static StackPanel Actions(params UIElement[] children)
    {
        var panel = Column(children);
        panel.Orientation = Orientation.Horizontal;
        return panel;
    }

    private static Grid Split(FrameworkElement left, FrameworkElement right)
    {
        var grid = new Grid { ColumnSpacing = 14 };
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        Grid.SetColumn(right, 1);
        grid.Children.Add(left);
        grid.Children.Add(right);
        return grid;
    }

    private async Task<T> VoiceAsync<T>(object request) where T : class =>
        (await CallAsync(request)).Deserialize<T>(JsonSerializerOptions.Web)
            ?? throw new InvalidDataException("No response from Voice.");

    private Button VoiceButton(string label, Func<Task> work, bool primary = false) =>
        ActionButton(label, () => WhileIdleAsync(work), primary);

    private Button Jump(string label, int page, bool primary = false) =>
        ActionButton(label, () => { GoTo(page); return Task.CompletedTask; }, primary);

    private void BuildPages()
    {
        ReceivePathsAsync = ReceiveVoiceFilesAsync;
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.AcceptedOperation = _running || _voiceBusy ? DataPackageOperation.None : DataPackageOperation.Copy;
            args.DragUIOverride.Caption = "Review a WAV or TXT file";
            args.Handled = true;
        };
        Root.Drop += async (_, args) =>
        {
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            args.Handled = true;
            var deferral = args.GetDeferral();
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    await ReceiveVoiceFilesAsync(items.Select(item => item.Path).ToArray());
                });
            }
            finally { deferral.Complete(); }
        };
        _stopVoice = ActionButton("Stop · Esc", () => ReadInputAsync(true), true);
        _retryVoice = VoiceButton("Retry", () => Task.CompletedTask);
        _stopVoice.Visibility = _retryVoice.Visibility = Visibility.Collapsed;
        _interim.Visibility = _inputHint.Visibility = Visibility.Collapsed;
        _interim.FontStyle = Windows.UI.Text.FontStyle.Italic;
        AutomationProperties.SetName(_level, "Speech input level");
        var status = Card(Column(Row(_inputTitle, _inputInfo, Actions(_stopVoice, _retryVoice)), _level, _inputHint, _interim));
        void Page(string name, string icon, FrameworkElement body)
        {
            int index = _voicePages.Count;
            var page = new Grid { RowSpacing = 12 };
            page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            page.RowDefinitions.Add(new RowDefinition());
            var content = new ContentControl { Content = body, HorizontalContentAlignment = HorizontalAlignment.Stretch };
            _voicePages.Add(content);
            var scroll = new ScrollViewer { Content = content };
            Grid.SetRow(scroll, 1);
            page.Children.Add(scroll);
            AddPage(name, icon, page, async () =>
            {
                _voicePage = index;
                if (status.Parent is Panel old) old.Children.Remove(status);
                page.Children.Add(status);
                if (!_running && !_voiceBusy) await WhileIdleAsync(index == 0 ? SyncReviewAsync : () => Task.CompletedTask);
                if (index == 2) ScheduleTrial();
            });
        }
        Page("Dictate", "\uE720", DictationPage());
        Page("Review", "\uE70F", ReviewPage());
        Page("Vocabulary", "\uE82D", VocabularyPage());
        Page("Output", "\uE8C8", OutputPage());
        _speechTimer.Tick += async (_, _) => await GuardAsync(() => ReadInputAsync(false));
        AppWindow.Changed += SpeechWindowChanged;
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
            await GuardAsync(() => ReadInputAsync(true)));
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () =>
            await GuardAsync(() => WhileIdleAsync(OpenVoiceAsync)));
        AddAccelerator(VirtualKey.C, VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift, async () =>
        {
            if (_voicePage == 3) await GuardAsync(() => WhileIdleAsync(CopyVoiceAsync));
        });
        AddAccelerator(VirtualKey.S, VirtualKeyModifiers.Control, async () =>
        {
            if (_voicePage == 3) await GuardAsync(() => WhileIdleAsync(SaveVoiceAsync));
        });
        CanClosePreviewAsync = async () =>
        {
            if (_running)
            {
                await ReadInputAsync(true);
                Notify("Stopping input. Close again after the last phrases are reviewed.");
                return false;
            }
            if (_voiceBusy) return false;
            bool unsaved = Modified || _document?.Dirty == true || RulesModified || _plain.Text.Length > 0
                || _heard.Text.Length > 0 || _replacement.Text.Length > 0;
            return !unsaved || await ConfirmAsync("Discard unsaved changes?",
                "Voice keeps no transcript history. Save Notes in Output and save personal vocabulary before closing.", "Discard and close");
        };
    }

    private async void SpeechWindowChanged(AppWindow sender, AppWindowChangedEventArgs args)
    {
        if (_running && _microphone && Minimized) await GuardAsync(() => ReadInputAsync(true));
    }

    partial void OnPreviewClosed()
    {
        _speechTimer.Stop();
        _trialTimer.Stop();
        AppWindow.Changed -= SpeechWindowChanged;
    }

    private void RefreshVoiceControls()
    {
        foreach (var page in _voicePages) page.IsEnabled = _document != null && !_running && !_voiceBusy;
        if (_retryVoice != null) _retryVoice.Visibility = ShowIf(_document == null && !_voiceBusy);
    }

    private async Task WhileIdleAsync(Func<Task> work)
    {
        if (_running || _voiceBusy) return;
        _voiceBusy = true;
        RefreshVoiceControls();
        try
        {
            if (_document == null)
            {
                _inputInfo.Text = "Opening local vocabulary…";
                var initial = await VoiceAsync<VoiceSetup>(new { op = "init" });
                _terms.Text = string.Join("\n", initial.Technical.Select(pair => $"{pair[0]}   →   {pair[1]}"));
                _format.ItemsSource = initial.Formats;
                _format.SelectedIndex = 0;
                SetDocument(initial.Document);
                SetRules(initial.Settings);
                _inputInfo.Text = "Offline · No audio or transcript history is saved.";
                if (initial.Warning != null) Notify(initial.Warning, InfoBarSeverity.Warning);
            }
            await work();
            if (_voicePage == 3 && !_running) await PrepareOutputAsync();
        }
        finally
        {
            _voiceBusy = false;
            if (_document == null) _inputInfo.Text = "Could not open this session. Close any other Voice preview and retry.";
            RefreshVoiceControls();
        }
    }

    private FrameworkElement DictationPage()
    {
        _plain.PlaceholderText = "Append existing writing without using speech recognition.";
        _plain.TextChanged += (_, _) => UpdatePlainStatus();
        var recent = new ScrollViewer { Content = _recent, MaxHeight = 174 };
        _recent.SizeChanged += (_, _) => recent.ChangeView(null, recent.ScrollableHeight, null, true);
        var check = VoiceButton("Check languages", async () =>
        {
            _languageInfo.Text = "Checking installed speech recognizers…";
            string? previous = _language.SelectedItem as string;
            _language.ItemsSource = null;
            try
            {
                var list = await VoiceAsync<Recognizer[]>(new { op = "languages", consent = true });
                var labels = list.Select(r => $"{r.Name}  ·  {r.Language}").ToArray();
                _language.ItemsSource = labels;
                int match = Array.FindIndex(labels, label => label == previous);
                _language.SelectedIndex = match >= 0 ? match : list.Length == 1 ? 0 : -1;
                _languageInfo.Text = list.Length > 0
                    ? "Match the speaker’s language. Pause between phrases. Stop or Esc ends input; minimizing requests a microphone stop."
                    : "No Microsoft desktop recognizer found. Check Windows Language options → Speech. Text review and output still work.";
            }
            catch
            {
                _languageInfo.Text = "Speech languages unavailable. Check again or use plain text below.";
                throw;
            }
        });
        var append = VoiceButton("Add text", async () =>
        {
            await SyncReviewAsync();
            SetDocument(await VoiceAsync<Transcript>(new { op = "append", text = Lines(_plain.Text) }));
            _plain.Text = "";
            GoTo(1);
        });
        return Column(
            Card(Column(Heading("Local Windows speech recognition"), _language, _languageInfo,
                Actions(check, VoiceButton("Start microphone", () => StartInputAsync(null), true),
                    VoiceButton("Open WAV or TXT", OpenVoiceAsync)),
                Note("Ctrl+O or drop one local file · 16-bit mono PCM WAV (8–48 kHz, up to 1 hour / 512 MiB) or UTF-8 TXT (256 KiB). Review first, then append to this session."))),
            _fileReview,
            Card(Column(_plain, _plainStatus, append)),
            Card(Column(Heading("Corrected transcript"), recent, _summary,
                Actions(Jump("Review text", 1, true), Jump("Format & copy", 3), VoiceButton("Clear", ClearVoiceAsync)))),
            new Expander
            {
                Header = "Input not working?",
                HorizontalAlignment = HorizontalAlignment.Stretch,
                Content = Column(
                    Note("Check Windows Settings → Time & language → Language & region → Language options → Speech. Install a matching Microsoft desktop recognizer if needed, then check languages again."),
                    Note("For a microphone, check the default speech input under System → Sound → Input and allow desktop apps in Privacy & security → Microphone."),
                    Note("For a recording, try 16 kHz mono 16-bit PCM WAV. Pauses help the recognizer finish a phrase. Unfinished guesses are not appended."))
            });
    }

    private void UpdatePlainStatus()
    {
        int size = Encoding.UTF8.GetByteCount(Lines(_plain.Text).Trim());
        int existing = Encoding.UTF8.GetByteCount(_document?.Raw ?? "");
        int remaining = Math.Max(0, 256 * 1024 - existing - (existing > 0 ? 1 : 0));
        _plainStatus.Text = size > remaining
            ? "Not enough room for this text. Shorten it or save and clear the current transcript."
            : $"{size:N0} bytes to append · {remaining:N0} bytes available for original input. Corrections also need to fit within 256 KiB.";
    }

    private async Task OpenVoiceAsync()
    {
        string? path = await OpenFileAsync(".wav", ".txt");
        if (path != null) await InspectVoiceAsync([path]);
    }

    private Task ReceiveVoiceFilesAsync(string[] paths)
    {
        if (_running || _voiceBusy)
            throw new InvalidOperationException("Finish the current input before opening a WAV or TXT file.");
        return WhileIdleAsync(() => InspectVoiceAsync(paths));
    }

    private async Task InspectVoiceAsync(string[] paths)
    {
        if (paths.Length != 1) throw new InvalidOperationException("Open one WAV or TXT file at a time.");
        if (_selectedFile != null && !await ConfirmAsync("Change selected input?",
            "If this file opens, it replaces the pending file only. The transcript and any manual edits stay in place.", "Review file")) return;
        var selected = await VoiceAsync<SelectedFile>(new { op = "inspect", paths });
        _selectedFile = selected;
        var accept = VoiceButton(selected.Wave ? "Transcribe WAV" : "Append text", async () =>
        {
            if (selected != _selectedFile) throw new InvalidOperationException("Review your current selection first.");
            if (selected.Wave)
            {
                await StartInputAsync(selected);
                return;
            }
            await SyncReviewAsync();
            SetDocument(await VoiceAsync<Transcript>(new { op = "appendSelected", ticket = selected.Ticket, consent = true }));
            DismissVoiceFile();
            GoTo(1);
        }, true);
        var dismiss = VoiceButton("Dismiss", async () =>
        {
            await CallAsync(new { op = "dismissInput", ticket = selected.Ticket });
            DismissVoiceFile();
        });
        var details = selected.Wave
            ? $"{TimeSpan.FromMilliseconds(selected.Duration):g} · Local mono PCM WAV. Choose a language above. The microphone stays off."
            : $"{selected.Words:N0} words · UTF-8 text\n\n{selected.Sample}";
        _fileReview.Children.Clear();
        _fileReview.Children.Add(Card(Column(Heading("Review selected file"), Note(selected.Path), Note(details),
            Actions(accept, dismiss))));
        _fileReview.Visibility = Visibility.Visible;
        GoTo(0);
        _fileReview.StartBringIntoView();
    }

    private void DismissVoiceFile()
    {
        _selectedFile = null;
        _fileReview.Children.Clear();
        _fileReview.Visibility = Visibility.Collapsed;
    }

    private async Task StartInputAsync(SelectedFile? selected)
    {
        int language = _language.SelectedIndex;
        if (language < 0) throw new InvalidOperationException("Check languages in Dictate and choose a Microsoft desktop speech language first.");
        bool microphone = selected == null;
        string source = microphone ? "microphone" : "wave";
        _sourceLabel = microphone ? "Default speech input" : Path.GetFileName(selected?.Path) ?? "Local WAV";
        var message = microphone
            ? "Use the default Windows speech microphone until you stop or minimize Voice. Obtain permission from anyone who may be heard. Audio is processed locally and not saved."
            : $"Append final phrases from {_sourceLabel}. Recognition reads the file directly; the microphone stays off.";
        if (!await ConfirmAsync(microphone ? "Start microphone?" : "Transcribe local WAV?",
            $"{message}\n\n{_language.SelectedItem}", microphone ? "Start listening" : "Transcribe")) return;
        await SyncReviewAsync();
        if (microphone && Minimized) return;
        ApplyInput(await VoiceAsync<InputStatus>(new { op = "start", source, ticket = selected?.Ticket, language, consent = true }));
        if (!microphone) DismissVoiceFile();
        if (microphone && Minimized) await ReadInputAsync(true);
    }

    private async Task ReadInputAsync(bool stop)
    {
        if (!_running) return;
        _requestStop |= stop;
        if (_readingInput) return;
        _readingInput = true;
        try
        {
            do
            {
                bool halt = _requestStop || (_microphone && Minimized);
                _requestStop = false;
                ApplyInput(await VoiceAsync<InputStatus>(new { op = halt ? "stop" : "poll" }));
            } while (_running && _requestStop);
            if (!_running && _voicePage == 3 && !_voiceBusy) await WhileIdleAsync(() => Task.CompletedTask);
        }
        catch (PreviewException) when (_running)
        {
            _requestStop = true;
            _inputTitle.Text = "Input interrupted · requesting stop";
            throw;
        }
        finally { _readingInput = false; }
    }

    private void ApplyInput(InputStatus state)
    {
        _running = state.Running;
        _microphone = state.Microphone;
        if (state.Document != null) SetDocument(state.Document);
        if (_stopVoice != null) _stopVoice.Visibility = ShowIf(_running && !state.Stopping);
        _level.Visibility = ShowIf(_running && _microphone);
        _level.Value = state.Level;
        string counts = $"{state.Phrases} final · {state.Rejected} unclear";
        if (_running)
        {
            _inputTitle.Text = state.Stopping ? "Stopping input…" : (_microphone, state.Started) switch
            {
                (true, true) => "Microphone active",
                (true, false) => "Starting microphone…",
                (false, true) => "Transcribing · mic off",
                _ => "Opening WAV…"
            };
            _inputInfo.Text = $"{state.Elapsed / 60:00}:{state.Elapsed % 60:00} · {counts} · {_sourceLabel}";
            string last = _document?.Reviewed ?? "";
            _inputHint.Text = state.Hint ?? "";
            _inputHint.Visibility = ShowIf(_inputHint.Text.Length > 0);
            _interim.Text = string.IsNullOrEmpty(state.Interim) ? last[(last.LastIndexOf('\n') + 1)..] : $"Hearing: {state.Interim}";
            _interim.Visibility = ShowIf(_interim.Text.Length > 0);
            Title = $"Rusty Voice · {_inputTitle.Text}";
            if (!_speechTimer.IsEnabled) _speechTimer.Start();
        }
        else
        {
            _speechTimer.Stop();
            _requestStop = false;
            Title = "Rusty Voice Preview";
            _interim.Text = _inputHint.Text = "";
            _interim.Visibility = _inputHint.Visibility = Visibility.Collapsed;
            _inputTitle.Text = "Microphone off";
            _inputInfo.Text = state.Phrases == 0 ? "No final phrases. Check the language and input, pause, then retry." : counts + " · Check the wording in Review.";
            if (state.Error != null) Notify(state.Error, InfoBarSeverity.Error);
        }
        RefreshVoiceControls();
    }

    private FrameworkElement ReviewPage()
    {
        _original.PlaceholderText = "Add input in Dictate to begin.";
        _review.PlaceholderText = "Correct names, punctuation and line breaks.";
        _review.TextChanged += (_, _) => UpdateEditSummary();
        var add = ActionButton("Add text", async () =>
        {
            await WhileIdleAsync(SyncReviewAsync);
            GoTo(0);
            _plain.StartBringIntoView();
            _plain.Focus(FocusState.Keyboard);
        });
        var reapply = VoiceButton("Reapply vocabulary", async () =>
        {
            if ((Modified || _document?.Manual == true) && !await ConfirmAsync("Replace manual edits?",
                "This rebuilds the corrected text from the original using the saved rules.", "Reapply")) return;
            SetDocument(await VoiceAsync<Transcript>(new { op = "reapply", consent = true }));
        });
        return Column(
            Card(Column(Heading("Check the wording"), _edits,
                Note("New phrases append without changing your edits. Reapply rebuilds from the original."),
                Actions(reapply, Jump("Vocabulary", 2), VoiceButton("Clear", ClearVoiceAsync), Jump("Format & copy", 3, true)))),
            Split(Card(_original), Card(_review)),
            Actions(add, VoiceButton("Open WAV or TXT", OpenVoiceAsync)));
    }

    private void UpdateEditSummary()
    {
        if (_document == null) return;
        bool changed = Modified;
        int bytes = Encoding.UTF8.GetByteCount(Lines(_review.Text));
        _edits.Text = $"{_document.Changes} automatic corrections · {bytes:N0} UTF-8 bytes"
            + ((_document.Manual || changed) ? " · Manually edited" : "")
            + ((_document.Dirty || changed) ? " · Unsaved" : "")
            + (bytes > 256 * 1024 ? "\nOver 256 KiB. Shorten the corrected text before adding input or formatting." : "");
        if (changed && _rendered != null)
        {
            _rendered = null;
            _exact.Text = "";
            _characters.Text = "The reviewed wording has changed.";
        }
    }

    private void SetDocument(Transcript doc)
    {
        _document = doc;
        if (Lines(_original.Text) != doc.Raw) _original.Text = doc.Raw;
        if (Lines(_review.Text) != doc.Reviewed) _review.Text = doc.Reviewed;
        _review.IsReadOnly = doc.Raw.Length == 0;
        _recent.Text = doc.Raw.Length == 0 ? "Final phrases appear here. Interim guesses are never inserted."
            : doc.Reviewed.Length == 0 ? "The corrected transcript is empty. Edit it or reapply vocabulary in Review." : doc.Reviewed;
        _summary.Text = doc.Raw.Length == 0 ? "No input yet" : $"{doc.Words:N0} words · {doc.Changes:N0} automatic changes";
        _rendered = null;
        UpdateEditSummary();
        UpdatePlainStatus();
    }

    private async Task SyncReviewAsync()
    {
        if (Modified) SetDocument(await VoiceAsync<Transcript>(new { op = "edit", text = Lines(_review.Text) }));
    }

    private async Task ClearVoiceAsync()
    {
        if (!await ConfirmAsync("Clear this transcript?", "Remove original and reviewed text from this session? Saved rules and exported files are unchanged.", "Clear")) return;
        SetDocument(await VoiceAsync<Transcript>(new { op = "clear", consent = true }));
        _inputInfo.Text = "Offline · No audio or transcript history is saved.";
        GoTo(0);
    }

    private FrameworkElement VocabularyPage()
    {
        _terms.IsTextSelectionEnabled = true;
        _rules.PlaceholderText = "river team => River Team";
        _technical.Checked += (_, _) => UpdateRuleStatus();
        _technical.Unchecked += (_, _) => UpdateRuleStatus();
        _rules.TextChanged += (_, _) => UpdateRuleStatus();
        AutomationProperties.SetName(_trial, "Try the saved rules");
        _trial.TextChanged += (_, _) => ScheduleTrial();
        _trialTimer.Tick += async (_, _) =>
        {
            _trialTimer.Stop();
            if (_running || _voicePage != 2 || _activeRules == null) return;
            if (_voiceBusy) { _trialTimer.Start(); return; }
            string sample = _trial.Text;
            var rules = _activeRules;
            await GuardAsync(async () =>
            {
                var result = await CallAsync(new { op = "tryRules", text = sample });
                if (_activeRules == rules && _trial.Text == sample)
                    _trialResult.Text = $"{result.GetProperty("corrected").GetString()}  ·  {result.GetProperty("changes").GetInt32()} changes";
            });
        };
        var add = ActionButton("Add line", () =>
        {
            if (string.IsNullOrWhiteSpace(_heard.Text) || string.IsNullOrWhiteSpace(_replacement.Text))
                throw new InvalidOperationException("Enter a heard phrase and a correction.");
            string previous = Lines(_rules.Text).TrimEnd('\n');
            _rules.Text = (previous.Length > 0 ? previous + "\n" : "") + $"{_heard.Text.Trim()} => {_replacement.Text.Trim()}";
            _heard.Text = _replacement.Text = "";
            return Task.CompletedTask;
        });
        var save = VoiceButton("Save & use", async () =>
        {
            var draft = Draft;
            SetRules(await VoiceAsync<SavedRules>(new { op = "saveRules", rules = new { technical = draft.Technical, entries = draft.Entries } }));
            Notify("Saved for future input. Choose Reapply in Review to update existing text.", InfoBarSeverity.Success);
        }, true);
        var revert = VoiceButton("Revert", async () =>
        {
            if (_activeRules != null && RulesModified && await ConfirmAsync("Discard unsaved rules?", "Restore the last saved vocabulary.", "Revert"))
                SetRules(_activeRules);
        });
        return Column(
            Card(Column(Heading("Personal corrections"), _ruleStatus,
                Note("One heard phrase => replacement per line. Whole phrases, case-insensitive, longest match first. Up to 256 rules / 32 KiB. Saved locally in plain text."),
                Split(_heard, _replacement), add, _rules, Actions(save, revert, Jump("Review", 1)))),
            Card(Column(_technical, Note("Built-in terms such as a p i → API are applied after recognition. Your rules take precedence."),
                new Expander { Header = "All technical terms", Content = _terms, HorizontalAlignment = HorizontalAlignment.Stretch })),
            Card(Column(Heading("Try the saved rules"), _trial, _trialResult)));
    }

    private void ScheduleTrial()
    {
        _trialTimer.Stop();
        _trialResult.Text = "";
        if (_voicePage == 2 && !string.IsNullOrEmpty(_trial.Text)) _trialTimer.Start();
    }

    private void SetRules(SavedRules saved)
    {
        _activeRules = saved;
        _technical.IsChecked = saved.Rules.Technical;
        _rules.Text = saved.Rules.Entries;
        ScheduleTrial();
        UpdateRuleStatus();
    }

    private void UpdateRuleStatus() => _ruleStatus.Text =
        $"{_activeRules?.Count ?? 0} custom rules active" + (RulesModified ? " · Unsaved changes" : "");

    private FrameworkElement OutputPage()
    {
        AutomationProperties.SetName(_format, "Output format");
        AutomationProperties.SetName(_filename, "New text file name");
        _exact.PlaceholderText = "Add text in Dictate or correct your transcript in Review.";
        _format.SelectionChanged += async (_, _) =>
        {
            if (_voicePage == 3 && !_voiceBusy) await GuardAsync(() => WhileIdleAsync(() => Task.CompletedTask));
        };
        return Column(
            Card(Column(Heading("Format the reviewed wording"),
                Actions(_format, VoiceButton("Copy for pasting", CopyVoiceAsync, true), Jump("Review", 1)),
                _exact, _characters,
                Note("Ctrl+Shift+C copies the exact output. Paste with Ctrl+V in your destination app. Voice never injects keystrokes."))),
            Card(Column(Heading("Save a new UTF-8 text file"),
                Row(Label("File name"), _filename, VoiceButton("Choose folder & save", SaveVoiceAsync)),
                Note("Ctrl+S · A .txt extension is added. Existing files are never replaced. Save Notes to keep the reviewed wording."))));
    }

    private async Task PrepareOutputAsync()
    {
        await SyncReviewAsync();
        if (_format.SelectedItem is not string format || (_rendered != null && _renderedFormat == format)) return;
        _exact.Text = "";
        _characters.Text = "Formatting…";
        _rendered = (await CallAsync(new { op = "output", format })).GetString() ?? "";
        _renderedFormat = format;
        _exact.Text = _rendered;
        _characters.Text = $"{_rendered.EnumerateRunes().Count():N0} characters";
    }

    private async Task<string> ReviewedOutputAsync()
    {
        await PrepareOutputAsync();
        if (string.IsNullOrEmpty(_rendered)) throw new InvalidOperationException("There is no reviewed text to export.");
        return _rendered;
    }

    private async Task CopyVoiceAsync()
    {
        var package = new DataPackage();
        package.SetText(await ReviewedOutputAsync());
        if (!Clipboard.SetContentWithOptions(package, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
            throw new InvalidOperationException("Clipboard unavailable. Try again or save the output instead.");
        Clipboard.Flush();
        Notify("Copied. Switch to your destination and press Ctrl+V.", InfoBarSeverity.Success);
    }

    private async Task SaveVoiceAsync()
    {
        string preview = await ReviewedOutputAsync();
        string name = _filename.Text.Trim();
        if (name.Length == 0 || name.EndsWith('.') || name.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
            throw new InvalidOperationException("Enter a file name, not a path.");
        if (!name.EndsWith(".txt", StringComparison.OrdinalIgnoreCase)) name += ".txt";
        string? folder = await OpenFolderAsync();
        if (folder == null) return;
        SetDocument(await VoiceAsync<Transcript>(new { op = "save", path = Path.Combine(folder, name), format = _renderedFormat, preview }));
        Notify($"Saved {name}.", InfoBarSeverity.Success);
    }
}

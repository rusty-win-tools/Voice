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
    private readonly TextBlock _inputInfo = Note("Opening local vocabulary…");
    private readonly TextBlock _interim = Caption("");
    private readonly TextBlock _inputHint = Note("");
    private readonly Grid _speechReadings = new() { Visibility = Visibility.Collapsed };
    private readonly TextBlock _elapsed = RustyUi.Cell("", numeric: true);
    private readonly TextBlock _finalCount = RustyUi.Cell("", numeric: true);
    private readonly TextBlock _rejectedCount = RustyUi.Cell("", numeric: true);
    private readonly ProgressBar _level = new() { Maximum = 100, Visibility = Visibility.Collapsed };
    private readonly ComboBox _language = new()
    {
        Header = "Microsoft desktop speech language", PlaceholderText = "Check for installed languages",
        HorizontalAlignment = HorizontalAlignment.Stretch
    };
    private readonly TextBlock _languageInfo = Note("Check languages to list local recognizers. This does not open a microphone or download anything.");
    private readonly StackPanel _fileReview = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly TextBox _plain = Multiline("Type or paste text", 122);
    private readonly TextBlock _plainStatus = Note("");
    private readonly ContentControl _appendText = new();
    private readonly TextBlock _recent = new() { TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };
    private readonly ScrollViewer _recentView = new() { MaxHeight = 306 };
    private readonly TextBlock _summary = Note("No input yet");
    private readonly ContentControl _clearInput = new(), _clearReview = new(), _reapply = new();
    private readonly TextBox _original = Multiline("Original input", 336, true);
    private readonly TextBox _review = Multiline("Corrected · editable", 336);
    private readonly TextBlock _edits = Note("");
    private readonly TextBox _rules = Multiline("Rules · one per line", 180);
    private readonly TextBox _heard = new() { Header = "Heard phrase", MaxLength = 128 };
    private readonly TextBox _replacement = new() { Header = "Replace with", MaxLength = 256 };
    private readonly CheckBox _technical = new() { Content = "Use built-in technical terms" };
    private readonly StackPanel _terms = new() { Spacing = 6 };
    private readonly TextBlock _ruleStatus = Note("");
    private readonly TextBlock _trialResult = Note("");
    private readonly TextBox _trial = new() { PlaceholderText = "Enter a phrase to test", MaxLength = 512 };
    private readonly DispatcherTimer _trialTimer = new() { Interval = TimeSpan.FromMilliseconds(200) };
    private readonly ComboBox _format = new() { Header = "Format", HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBlock _formatInfo = Note("");
    private readonly TextBox _exact = Multiline("Exact output", 245, true);
    private readonly TextBlock _characters = Note("");
    private readonly TextBox _filename = new() { Header = "File name", Text = "Transcript", MaxLength = 160 };
    private readonly ContentControl _copyOutput = new() { IsEnabled = false };
    private readonly ContentControl _saveOutput = new() { IsEnabled = false };
    private readonly DispatcherTimer _speechTimer = new() { Interval = TimeSpan.FromMilliseconds(170) };
    private Button? _stopVoice, _retryVoice, _waveAccept;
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

    private const double ReviewSplit = 680;
    private const double OutputSplit = 710;

    private void SizeVoicePage(int page, double width, double height)
    {
        if (height <= 0) return;
        switch (page)
        {
            case 0:
                _recentView.MaxHeight = Math.Clamp(height - 205, 155, 625);
                _plain.Height = Math.Clamp(height * .2, 104, 220);
                break;
            case 1:
                _original.Height = _review.Height = Math.Max(210, (height - 145) / (width < ReviewSplit ? 2 : 1));
                break;
            case 2:
                _rules.Height = Math.Clamp(height - 338, 144, 610);
                break;
            case 3:
                _exact.Height = Math.Max(215, height - (width < OutputSplit ? 295 : 165));
                break;
        }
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
        _interim.TextWrapping = TextWrapping.Wrap;
        _interim.MaxLines = 2;
        _inputInfo.VerticalAlignment = VerticalAlignment.Center;
        AutomationProperties.SetName(_level, "Speech input level");
        _speechReadings.Children.Add(RustyUi.Cells(
            (Row(Caption("Elapsed"), new Grid(), _elapsed), 1.15),
            (Row(Caption("Final phrases"), new Grid(), _finalCount), 1.3),
            (Row(Caption("Unclear"), new Grid(), _rejectedCount), 1)));
        var status = RustyUi.Inset(Column(Row(_inputTitle, _inputInfo, RustyUi.Toolbar(_stopVoice, _retryVoice)),
            _speechReadings, _level, _inputHint, _interim));
        void Page(string name, string icon, FrameworkElement body)
        {
            int index = _voicePages.Count;
            var page = new Grid { RowSpacing = 12 };
            page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            page.RowDefinitions.Add(new RowDefinition());
            var content = new ContentControl { Content = body, HorizontalContentAlignment = HorizontalAlignment.Stretch };
            _voicePages.Add(content);
            var scroll = new ScrollViewer { Content = content };
            scroll.SizeChanged += (_, args) => SizeVoicePage(index, args.NewSize.Width, args.NewSize.Height);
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
                ShowTechnicalTerms(initial.Technical);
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
            if (_document == null) _inputInfo.Text = "Could not open this session. Close any other Voice window and retry.";
            RefreshVoiceControls();
        }
    }

    private FrameworkElement DictationPage()
    {
        _plain.PlaceholderText = "Append existing writing without using speech recognition.";
        _plain.TextChanged += (_, _) => UpdatePlainStatus();
        _recentView.Content = _recent;
        AutomationProperties.SetName(_recentView, "Corrected transcript");
        _recent.SizeChanged += (_, _) => _recentView.ChangeView(null, _recentView.ScrollableHeight, null, true);
        var start = VoiceButton("Start microphone", () => StartInputAsync(null), true);
        start.IsEnabled = false;
        _language.SelectionChanged += (_, _) =>
        {
            start.IsEnabled = _language.SelectedIndex >= 0;
            if (_waveAccept != null) _waveAccept.IsEnabled = _language.SelectedIndex >= 0;
            ToolTipService.SetToolTip(_language, _language.SelectedItem);
        };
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
                _language.PlaceholderText = list.Length > 0 ? "Choose the speaker’s language" : "No recognizers installed";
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
        _appendText.Content = VoiceButton("Add text", async () =>
        {
            await SyncReviewAsync();
            SetDocument(await VoiceAsync<Transcript>(new { op = "append", text = Lines(_plain.Text) }));
            _plain.Text = "";
            GoTo(1);
        });
        var open = VoiceButton("Open WAV or TXT", OpenVoiceAsync);
        ToolTipService.SetToolTip(open, "Review one local file (Ctrl+O)");
        var speech = Card(Column(_language, RustyUi.Toolbar(check, start), _languageInfo));
        var writing = Card(Column(_plain, _plainStatus, _appendText));
        var files = Card(Column(open, Note("Ctrl+O or drop one file. Review it before appending."),
            Note("Mono 16-bit PCM WAV · 8–48 kHz · Up to 1 hour / 512 MiB\nUTF-8 TXT · Up to 256 KiB")));
        _clearInput.Content = VoiceButton("Clear", ClearVoiceAsync);
        var transcript = Card(Column(Heading("Corrected transcript"), _summary, RustyUi.Inset(_recentView),
            RustyUi.Toolbar(Jump("Review text", 1, true), Jump("Format & copy", 3), _clearInput)));
        var help = new Expander
        {
            Header = "Input not working?",
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = Column(
                Note("Check Windows Settings → Time & language → Language & region → Language options → Speech. Install a matching Microsoft desktop recognizer if needed, then check languages again."),
                Note("For a microphone, check the default speech input under System → Sound → Input and allow desktop apps in Privacy & security → Microphone."),
                Note("For a recording, try 16 kHz mono 16-bit PCM WAV. Pauses help the recognizer finish a phrase. Unfinished guesses are not appended."))
        };
        return Column(_fileReview, RustyUi.Pair(Column(speech, files, writing), Column(transcript, help), 700, .97));
    }

    private void UpdatePlainStatus()
    {
        string text = Lines(_plain.Text);
        int size = Encoding.UTF8.GetByteCount(text.Trim());
        int existing = Encoding.UTF8.GetByteCount(_document?.Raw ?? "");
        int remaining = Math.Max(0, 256 * 1024 - existing - (existing > 0 ? 1 : 0));
        bool tooLarge = size > remaining || Encoding.UTF8.GetByteCount(text) > 256 * 1024;
        _appendText.IsEnabled = size > 0 && !tooLarge;
        _plainStatus.Text = tooLarge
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
        _waveAccept = selected.Wave ? accept : null;
        accept.IsEnabled = !selected.Wave || _language.SelectedIndex >= 0;
        var path = Note(selected.Path);
        path.IsTextSelectionEnabled = true;
        var details = Column(Heading("Review selected file"), path, Note(selected.Wave
            ? $"{TimeSpan.FromMilliseconds(selected.Duration):g} · Local mono PCM WAV. Choose a speech language first. The microphone stays off."
            : $"{selected.Words:N0} words · UTF-8 text"));
        if (!selected.Wave && !string.IsNullOrEmpty(selected.Sample))
        {
            var sample = Note(selected.Sample);
            sample.IsTextSelectionEnabled = true;
            details.Children.Add(RustyUi.Inset(new ScrollViewer { Content = sample, MaxHeight = 105 }));
        }
        _fileReview.Children.Clear();
        _fileReview.Children.Add(Card(RustyUi.Pair(details, RustyUi.Toolbar(accept, dismiss), 635, 1.55)));
        _fileReview.Visibility = Visibility.Visible;
        GoTo(0);
        _fileReview.StartBringIntoView();
    }

    private void DismissVoiceFile()
    {
        _selectedFile = null;
        _waveAccept = null;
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
        _speechReadings.Visibility = ShowIf(_running);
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
            _inputInfo.Text = _sourceLabel;
            _elapsed.Text = $"{state.Elapsed / 60:00}:{state.Elapsed % 60:00}";
            _finalCount.Text = $"{state.Phrases:N0}";
            _rejectedCount.Text = $"{state.Rejected:N0}";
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
            Title = "Rusty Voice";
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
        _reapply.Content = VoiceButton("Reapply vocabulary", async () =>
        {
            if ((Modified || _document?.Manual == true) && !await ConfirmAsync("Replace manual edits?",
                "This rebuilds the corrected text from the original using the saved rules.", "Reapply")) return;
            SetDocument(await VoiceAsync<Transcript>(new { op = "reapply", consent = true }));
        });
        _clearReview.Content = VoiceButton("Clear", ClearVoiceAsync);
        ToolTipService.SetToolTip(_reapply, "Rebuild the corrected text from the original using saved rules.");
        return Column(
            RustyUi.Toolbar(Jump("Format & copy", 3, true), _reapply, Jump("Vocabulary", 2),
                add, VoiceButton("Open WAV or TXT", OpenVoiceAsync), _clearReview),
            RustyUi.Pair(Card(_original), Card(_review), ReviewSplit),
            _edits, Note("New phrases preserve your edits. Reapply rebuilds the corrected text from the original."));
    }

    private void UpdateEditSummary()
    {
        if (_document == null) return;
        bool changed = Modified;
        int bytes = Encoding.UTF8.GetByteCount(Lines(_review.Text));
        _edits.Text = $"{_document.Changes:N0} automatic corrections · {bytes:N0} UTF-8 bytes"
            + ((_document.Manual || changed) ? " · Manually edited" : "")
            + ((_document.Dirty || changed) ? " · Unsaved" : "")
            + (bytes > 256 * 1024 ? "\nOver 256 KiB. Shorten the corrected text before adding input or formatting." : "");
        if (changed && _rendered != null) ResetOutput();
    }

    private void SetDocument(Transcript doc)
    {
        _document = doc;
        if (Lines(_original.Text) != doc.Raw) _original.Text = doc.Raw;
        if (Lines(_review.Text) != doc.Reviewed) _review.Text = doc.Reviewed;
        bool hasInput = doc.Raw.Length > 0;
        _review.IsReadOnly = !hasInput;
        _clearInput.IsEnabled = _clearReview.IsEnabled = _reapply.IsEnabled = hasInput;
        _recent.Text = !hasInput ? "Choose a speech language, open a file or add text. Only final phrases enter the transcript."
            : doc.Reviewed.Length == 0 ? "The corrected transcript is empty. Edit it or reapply vocabulary in Review." : doc.Reviewed;
        _summary.Text = !hasInput ? "No input yet" : $"{doc.Words:N0} words · {doc.Changes:N0} automatic changes"
            + (doc.Dirty ? " · Unsaved" : "");
        ResetOutput();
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

    private void ShowTechnicalTerms(string[][] pairs)
    {
        _terms.Children.Clear();
        _terms.Children.Add(RustyUi.Cells((Caption("Heard phrase"), 1.15), (Caption("Correction"), 1)));
        foreach (var pair in pairs)
        {
            var heard = RustyUi.Cell(pair[0]);
            var replacement = RustyUi.Cell(pair[1]);
            heard.IsTextSelectionEnabled = replacement.IsTextSelectionEnabled = true;
            _terms.Children.Add(RustyUi.Cells((heard, 1.15), (replacement, 1)));
        }
    }

    private FrameworkElement VocabularyPage()
    {
        _rules.PlaceholderText = "river team => River Team";
        _heard.PlaceholderText = "river team";
        _replacement.PlaceholderText = "River Team";
        _technical.Checked += (_, _) => UpdateRuleStatus();
        _technical.Unchecked += (_, _) => UpdateRuleStatus();
        _rules.TextChanged += (_, _) => UpdateRuleStatus();
        AutomationProperties.SetName(_trial, "Try the saved rules");
        _trialResult.IsTextSelectionEnabled = true;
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
        var editor = Card(Column(Heading("Personal corrections"), _ruleStatus,
            RustyUi.Pair(_heard, _replacement, 360), add, _rules,
            Note("Use heard phrase => replacement. Whole phrases match regardless of case, longest first. Up to 256 rules / 32 KiB, saved locally in plain text."),
            RustyUi.Toolbar(save, revert, Jump("Review", 1))));
        var trial = Card(Column(Heading("Try the saved rules"), _trial, RustyUi.Inset(_trialResult)));
        var builtIn = Card(Column(_technical,
            Note("Voice applies terms like a p i → API after recognition. Personal rules take precedence. Choose Save & use to apply changes to future input."),
            new Expander
            {
                Header = "All technical terms",
                Content = new ScrollViewer { Content = _terms, MaxHeight = 312 },
                HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch
            }));
        return RustyUi.Pair(editor, Column(trial, builtIn), 675, 1.35);
    }

    private void ScheduleTrial()
    {
        _trialTimer.Stop();
        _trialResult.Text = string.IsNullOrEmpty(_trial.Text)
            ? "Test the last saved vocabulary without changing your transcript."
            : "Checking the saved rules…";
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

    private void UpdateRuleStatus()
    {
        int bytes = Encoding.UTF8.GetByteCount(Lines(_rules.Text));
        _ruleStatus.Text = $"{_activeRules?.Count ?? 0} custom rules active · {bytes:N0} bytes"
            + (RulesModified ? " · Unsaved changes" : "")
            + (bytes > 32 * 1024 ? " · Over 32 KiB" : "");
    }

    private FrameworkElement OutputPage()
    {
        AutomationProperties.SetName(_format, "Output format");
        AutomationProperties.SetName(_filename, "New text file name");
        _exact.PlaceholderText = "Add text in Dictate or correct your transcript in Review.";
        _format.SelectionChanged += async (_, _) =>
        {
            _formatInfo.Text = _format.SelectedItem switch
            {
                "Notes" => "Keep the reviewed wording and line breaks.",
                "Chat" => "Combine the text into one line.",
                "Email" => "Add a greeting, paragraphs and a sign-off.",
                "Checklist" => "Turn each nonempty line into a Markdown task.",
                "Code comment" => "Prefix each line with //.",
                _ => ""
            };
            if (_voicePage == 3 && !_voiceBusy) await GuardAsync(() => WhileIdleAsync(() => Task.CompletedTask));
        };
        _copyOutput.Content = VoiceButton("Copy for pasting", CopyVoiceAsync, true);
        _saveOutput.Content = VoiceButton("Choose folder & save", SaveVoiceAsync);
        var preview = Card(Column(_format, _formatInfo, _exact, _characters));
        var copy = Card(Column(RustyUi.Toolbar(_copyOutput, Jump("Review", 1)),
            Note("Ctrl+Shift+C copies the exact output. Paste with Ctrl+V in your destination app. Voice never injects keystrokes.")));
        var save = Card(Column(Heading("Save a new UTF-8 file"), _filename, _saveOutput,
            Note("Ctrl+S · Voice adds .txt and never replaces an existing file. Save Notes to keep your reviewed wording.")));
        return RustyUi.Pair(preview, Column(copy, save), OutputSplit, 1.52);
    }

    private void ResetOutput()
    {
        _rendered = null;
        _exact.Text = _characters.Text = "";
        _copyOutput.IsEnabled = _saveOutput.IsEnabled = false;
    }

    private async Task PrepareOutputAsync()
    {
        await SyncReviewAsync();
        if (_format.SelectedItem is not string format || (_rendered != null && _renderedFormat == format)) return;
        ResetOutput();
        _characters.Text = "Formatting…";
        _rendered = (await CallAsync(new { op = "output", format })).GetString() ?? "";
        _renderedFormat = format;
        _exact.Text = _rendered;
        _copyOutput.IsEnabled = _saveOutput.IsEnabled = _rendered.Length > 0;
        _characters.Text = _rendered.Length > 0 ? $"{_rendered.EnumerateRunes().Count():N0} characters"
            : "No reviewed text to copy or save.";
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

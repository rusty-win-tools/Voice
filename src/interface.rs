use crate::{DICTATE, OUTPUT, Prompt, REVIEW, Voice};
use pulse_ui::{self as pulse, egui::*};
use voice::{
    files::TEXT_LIMIT,
    speech::Input,
    transcript::{Destination, TECHNICAL},
};

impl Voice {
    pub fn progress(&self, ui: &mut Ui) {
        let Some(job) = &self.job else { return };
        let t = self.shell.t;
        let Some(capture) = &job.capture else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(&job.label);
            });
            return;
        };
        pulse::panel(ui, t, |ui| {
            let status = match (capture.microphone, capture.active, job.stopping()) {
                (_, _, true) => "Stopping input…",
                (true, false, _) => "Starting microphone…",
                (true, true, _) => "Microphone active",
                (false, false, _) => "Opening WAV…",
                (false, true, _) => "Transcribing WAV • mic off",
            };
            ui.horizontal(|ui| {
                let color = if capture.microphone {
                    t.danger
                } else {
                    t.accent
                };
                ui.label(RichText::new(status).font(pulse::bold(18.)).color(color));
                let elapsed = capture.started.elapsed().as_secs();
                ui.label(format!("{:02}:{:02}", elapsed / 60, elapsed % 60));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !job.stopping(),
                            Button::new(
                                RichText::new("Stop  •  Esc")
                                    .font(pulse::bold(16.))
                                    .color(t.contrast),
                            )
                            .fill(t.danger),
                        )
                        .clicked()
                    {
                        job.stop();
                    }
                });
            });
            if capture.microphone {
                pulse::meter(ui, t, capture.level as f32 / 100., t.accent);
            }
            ui.add(
                Label::new(pulse::small(
                    t,
                    format!(
                        "{}   •   {} final   •   {} unclear",
                        job.label, capture.phrases, capture.rejected
                    ),
                ))
                .truncate(),
            );
            if !capture.interference.is_empty() {
                ui.colored_label(t.warning, capture.interference);
            }
            if !capture.partial.is_empty() {
                ui.add(
                    Label::new(RichText::new(format!("Hearing: {}", capture.partial)).italics())
                        .truncate(),
                );
            } else if let Some(last) = self.session.reviewed.lines().last() {
                ui.add(Label::new(last).truncate());
            }
        });
    }

    fn input_buttons(&mut self, ui: &mut Ui) {
        if ui
            .button("Add text…")
            .on_hover_text("Type or paste • not speech recognition")
            .clicked()
        {
            self.prompt = Some(Prompt::AddText(String::new()));
        }
        if ui
            .button("Open WAV or TXT…")
            .on_hover_text("Append a local file  •  Ctrl+O")
            .clicked()
        {
            self.choose(ui.ctx());
        }
    }

    pub fn dictate(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        pulse::header(ui, "Dictate", |ui| self.input_buttons(ui));
        if self.job.as_ref().is_none_or(|job| job.capture.is_none()) {
            pulse::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    pulse::badge(ui, t, "Microphone off");
                    ui.label(pulse::small(t, "Local Windows speech recognition"));
                });
                if self.devices.is_empty() {
                    if self.job.is_none() {
                        ui.label(pulse::section("No desktop speech language detected"));
                        ui.label("Check Settings → Time & language → Language & region → Language options → Speech. A Microsoft desktop (SAPI) recognizer is required; online dictation alone is not enough.");
                        ui.label(pulse::small(t, "Voice will not download a language. You can still add text, review and format it."));
                        if ui.button("Check again").clicked() {
                            self.error = None;
                            self.check_engines(ui.ctx());
                        }
                    }
                } else {
                    ui.horizontal(|ui| {
                        ComboBox::from_id_salt("installed-recognizers")
                            .selected_text(&self.devices[self.selected].name)
                            .width((ui.available_width() - 126.).min(550.))
                            .show_ui(ui, |ui| {
                                for (i, device) in self.devices.iter().enumerate() {
                                    ui.selectable_value(&mut self.selected, i, &device.name);
                                }
                            });
                        if ui.button("Refresh").clicked() {
                            self.error = None;
                            self.check_engines(ui.ctx());
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        if pulse::primary(ui, t, "Start microphone").clicked() {
                            self.start(ui.ctx(), Input::Microphone);
                        }
                        ui.label(pulse::small(
                            t,
                            "Uses the default speech input. Stop or Esc ends listening.",
                        ));
                    });
                    ui.label("Pause between phrases and wait for final text before stopping. Minimizing also requests Stop.");
                }
                ui.label(pulse::small(t, "Drag in one file • 16-bit mono PCM WAV or UTF-8 TXT. Both append to the current transcript."));
            });
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        if self.session.raw.is_empty() {
            pulse::empty(
                ui,
                t,
                "\u{e720}",
                "No transcript yet",
                "Only final phrases enter the transcript. Nothing is copied or saved automatically.",
            );
        } else {
            pulse::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(pulse::section("Corrected transcript"));
                    ui.label(pulse::small(
                        t,
                        format!("{} words", self.session.reviewed.split_whitespace().count()),
                    ));
                });
                ScrollArea::vertical()
                    .id_salt("recent")
                    .stick_to_bottom(true)
                    .max_height(180.)
                    .show(ui, |ui| {
                        ui.add(Label::new(&self.session.reviewed).wrap().selectable(true));
                    });
                ui.horizontal_wrapped(|ui| {
                    if pulse::primary(ui, t, "Review text").clicked() {
                        self.page = REVIEW;
                    }
                    if ui.button("Format & copy").clicked() {
                        self.page = OUTPUT;
                    }
                    if ui.button("Clear…").clicked() {
                        self.prompt = Some(Prompt::Clear);
                    }
                });
            });
        }
        ui.collapsing("Input not working?", |ui| {
            ui.label("Check Settings → System → Sound → Input and the default speech microphone. In Privacy & security → Microphone, allow desktop apps. Select a matching speech language, Refresh and try again.");
            ui.label("If a recording is rejected, export 16 kHz, mono, signed 16-bit PCM WAV. A WAV is never routed to your microphone.");
        });
    }

    pub fn review(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        pulse::header(ui, "Review", |ui| self.input_buttons(ui));
        if self.session.raw.is_empty() {
            pulse::empty(
                ui,
                t,
                "\u{e70f}",
                "Nothing to review",
                "Use Dictate, open a file or add text.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            pulse::badge(
                ui,
                t,
                &format!("{} automatic changes", self.session.changes),
            );
            if self.session.manual {
                ui.label(pulse::small(t, "Manually edited"));
            }
            if ui
                .button("Reapply")
                .on_hover_text("Rebuild from the original using saved vocabulary")
                .clicked()
            {
                if self.session.manual {
                    self.prompt = Some(Prompt::Reapply);
                } else {
                    self.reapply(ui.ctx());
                }
            }
            if ui.button("Clear…").clicked() {
                self.prompt = Some(Prompt::Clear);
            }
            if pulse::primary(ui, t, "Format & copy").clicked() {
                self.page = OUTPUT;
            }
        });
        ui.label(pulse::small(
            t,
            "Edit the corrected text. New phrases append without replacing your changes.",
        ));
        let height = (ui.available_height() - 86.).clamp(180., 540.);
        let mut edited = false;
        pulse::card_row(ui, t, 2, |columns| {
            let raw = &mut columns[0];
            raw.label(pulse::section("Original input"));
            ScrollArea::vertical()
                .id_salt("source")
                .auto_shrink([false, false])
                .max_height(height)
                .show(raw, |ui| {
                    ui.add(Label::new(&self.session.raw).wrap().selectable(true));
                });
            let review = &mut columns[1];
            review.label(pulse::section("Corrected • editable"));
            ScrollArea::vertical()
                .id_salt("review")
                .auto_shrink([false, false])
                .max_height(height)
                .show(review, |ui| {
                    edited = ui
                        .add(
                            TextEdit::multiline(&mut self.session.reviewed)
                                .id_salt(("reviewed", self.revision))
                                .char_limit(TEXT_LIMIT)
                                .desired_width(f32::INFINITY)
                                .min_size(vec2(0., height))
                                .desired_rows(12),
                        )
                        .changed();
                });
        });
        if edited {
            self.session.manual = true;
            self.session.dirty = true;
        }
        if self.session.reviewed.len() > TEXT_LIMIT {
            ui.colored_label(
                t.warning,
                "Over 256 KiB. Save or shorten before adding more input.",
            );
        }
    }

    pub fn vocabulary(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        pulse::header(ui, "Vocabulary", |ui| {
            if pulse::primary(ui, t, "Save & use").clicked() {
                self.apply_settings(ui.ctx());
            }
            if ui
                .add_enabled(self.draft != self.saved, Button::new("Revert"))
                .clicked()
            {
                self.draft = self.saved.clone();
            }
        });
        ui.horizontal_wrapped(|ui| {
            pulse::badge(
                ui,
                t,
                &format!("{} custom rules active", self.dictionary.custom_count),
            );
            if self.saved != self.draft {
                ui.colored_label(t.warning, "Unsaved changes");
            }
        });
        pulse::panel(ui, t, |ui| {
            ui.checkbox(&mut self.draft.technical, "Use technical vocabulary");
            ui.label(pulse::small(t, "For example: a p i → API, type script → TypeScript, see plus plus → C++. Applied after recognition, never to the Windows model."));
            ui.collapsing("All technical terms", |ui| {
                for &(from, to) in TECHNICAL {
                    pulse::property(ui, t, from, to);
                }
            });
        });
        pulse::panel(ui, t, |ui| {
            ui.label(pulse::section("Personal corrections"));
            ui.label(pulse::small(t, "One phrase => correction per line. Whole phrases, case-insensitive. Longest match first. Your rules override built-ins."));
            ui.horizontal(|ui| {
                let width = ((ui.available_width() - 165.) / 2.).max(80.);
                ui.add(
                    TextEdit::singleline(&mut self.heard)
                        .desired_width(width)
                        .hint_text("Heard phrase"),
                );
                ui.label("→");
                ui.add(
                    TextEdit::singleline(&mut self.correction)
                        .desired_width(width)
                        .hint_text("Replace with"),
                );
                let ready = !self.heard.trim().is_empty() && !self.correction.trim().is_empty();
                if ui.add_enabled(ready, Button::new("Add line")).clicked() {
                    if !self.draft.entries.is_empty() && !self.draft.entries.ends_with('\n') {
                        self.draft.entries.push('\n');
                    }
                    self.draft.entries.push_str(&format!(
                        "{} => {}",
                        self.heard.trim(),
                        self.correction.trim()
                    ));
                    self.heard.clear();
                    self.correction.clear();
                }
            });
            ScrollArea::vertical()
                .id_salt("rules")
                .max_height(170.)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut self.draft.entries)
                            .font(TextStyle::Monospace)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .hint_text("Example: river team => River Team"),
                    );
                });
            ui.label(pulse::small(t, "Edit or remove lines directly. Save & use, then Reapply in Review to change existing text."));
        });
        pulse::panel(ui, t, |ui| {
            ui.label(pulse::section("Try the saved rules"));
            ui.add(
                TextEdit::singleline(&mut self.test_phrase)
                    .char_limit(512)
                    .desired_width(f32::INFINITY)
                    .hint_text("Enter a phrase • not added to the transcript"),
            );
            if !self.test_phrase.is_empty()
                && let Ok((preview, changes)) = self.dictionary.apply(&self.test_phrase)
            {
                ui.label(format!("{preview}   •   {changes} changes"));
            }
        });
    }

    pub fn output(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        pulse::header(ui, "Output", |ui| {
            if ui.button("Review").clicked() {
                self.page = REVIEW;
            }
        });
        if self.session.reviewed.trim().is_empty() {
            pulse::empty(
                ui,
                t,
                "\u{e8c8}",
                "No corrected text",
                "Start in Dictate or edit your transcript in Review.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for destination in Destination::ALL {
                ui.selectable_value(&mut self.destination, destination, destination.name());
            }
        });
        let preview = self.destination.format(&self.session.reviewed);
        ui.horizontal_wrapped(|ui| {
            if pulse::primary(ui, t, "Copy for pasting")
                .on_hover_text("Ctrl+Shift+C")
                .clicked()
            {
                self.copy();
            }
            if ui.button("Save as TXT…").on_hover_text("Ctrl+S").clicked() {
                self.save_output(ui.ctx());
            }
            ui.label(pulse::small(
                t,
                format!("{} characters", preview.chars().count()),
            ));
        });
        ui.label(pulse::small(t, "Paste with Ctrl+V in the destination app. Windows clipboard history or sync may retain copied text."));
        let height = (ui.available_height() - 84.).clamp(130., 580.);
        pulse::panel(ui, t, |ui| {
            ui.label(pulse::section("Exact output"));
            ScrollArea::vertical()
                .max_height(height)
                .id_salt("output-text")
                .show(ui, |ui| {
                    let mut value = RichText::new(preview);
                    if self.destination == Destination::Code {
                        value = value.monospace();
                    }
                    ui.add(Label::new(value).wrap().selectable(true));
                });
        });
    }

    pub fn modal(&mut self, ctx: &Context) {
        let Some(mut prompt) = self.prompt.take() else {
            return;
        };
        let t = self.shell.t;
        let (title, body, button) = match prompt {
            Prompt::Clear => (
                "Clear this transcript?",
                "Removes both original and reviewed text from this session. Your saved vocabulary and exported files are unchanged.",
                "Clear transcript",
            ),
            Prompt::Close => (
                "Discard unsaved changes?",
                "Voice does not keep transcript history. Save Notes in Output and save any vocabulary changes before closing.",
                "Discard and close",
            ),
            Prompt::Reapply => (
                "Replace manual edits?",
                "Rebuilds corrected text from original input with the saved rules. Your manual changes will be lost.",
                "Reapply",
            ),
            Prompt::AddText(_) => (
                "Append plain text",
                "Type or paste an existing transcript. This does not use speech recognition.",
                "Append",
            ),
        };
        let mut confirm = false;
        let close = pulse::dialog(ctx, t, title, |ui| {
            ui.label(body);
            let mut valid = true;
            if let Prompt::AddText(text) = &mut prompt {
                ScrollArea::vertical().max_height(215.).show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(text)
                            .desired_rows(7)
                            .desired_width(f32::INFINITY),
                    );
                });
                valid = !text.trim().is_empty() && text.len() <= TEXT_LIMIT;
                if text.len() > TEXT_LIMIT {
                    ui.colored_label(t.warning, "Limit the input to 256 KiB.");
                }
            }
            ui.horizontal(|ui| {
                confirm = ui
                    .add_enabled_ui(valid, |ui| pulse::primary(ui, t, button))
                    .inner
                    .clicked();
                ui.button("Cancel").clicked() || confirm
            })
            .inner
        });
        if !close {
            self.prompt = Some(prompt);
            return;
        }
        if !confirm {
            return;
        }
        match prompt {
            Prompt::Clear => {
                self.session = Default::default();
                self.status.clear();
                self.page = DICTATE;
                self.revision += 1;
            }
            Prompt::Close => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Prompt::Reapply => self.reapply(ctx),
            Prompt::AddText(text) => self.add_text(ctx, move || Ok(text)),
        }
    }
}

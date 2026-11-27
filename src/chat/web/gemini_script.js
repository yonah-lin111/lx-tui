// Google Gemini web chat stream driver for `ego-browser nodejs`.
//
// Requires `gemini_helpers.js` and `gemini_images.js` to be prepended ahead of this file.

async function main() {
  await activateTaskSpace();
  const current = await pageInfo().catch(() => null);
  const currentUrl = (current && current.url) || '';
  if (!currentUrl.startsWith('https://gemini.google.com')) {
    await openOrReuseTab(HOME, { wait: true, timeout: 25 });
  }
  await installPermissionGuard();

  let loggedIn = false;
  // 冷启动/慢网络下 Gemini 的 Angular 外壳可能晚于标签页 load 事件完成渲染，
  // 这里给足等待时间；真正的未登录页会命中 signIn 提前退出。
  const loginDeadline = Date.now() + 20000;
  while (Date.now() < loginDeadline) {
    const state = await js(String.raw`
      (() => {
        if (location.hostname === 'accounts.google.com') return { ready: false, signIn: true };
        if (location.hostname !== 'gemini.google.com') return { ready: false, signIn: false };
        const signInLink = Boolean(
          document.querySelector(
            'a[href*="accounts.google.com/ServiceLogin"], a[aria-label="登录"]:not([href^="/app/"]), a[aria-label="Sign in"]:not([href^="/app/"])'
          )
        );
        const hasComposer = Boolean(
          document.querySelector('.ql-editor[contenteditable="true"], rich-textarea, [data-test-id="bard-mode-menu-button"]')
        );
        return { ready: !signInLink && hasComposer, signIn: signInLink && !hasComposer };
      })()
    `).catch(() => ({ ready: false, signIn: false }));
    if (state && state.ready) {
      loggedIn = true;
      break;
    }
    if (state && state.signIn) {
      break;
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  if (!loggedIn) {
    await handOffTaskSpace();
    await emit({ event: 'login_required', url: HOME });
    return;
  }

  if (ACTION !== 'chat') {
    await runNonChatAction(currentUrl);
    return;
  }

  if (FIRST_TURN && EDIT_INDEX < 0) {
    await ensureFreshChat();
  } else if (SESSION_ID && !currentUrl.includes(SESSION_ID)) {
    await openOrReuseTab(HOME + '/' + SESSION_ID, { wait: true, timeout: 25 });
    await installPermissionGuard();
  }

  await ensureGeminiIdle();
  if (EDIT_INDEX >= 0) {
    await waitGeminiHistoryReady(EDIT_INDEX + 1);
  }

  // Synchronize selected Gemini model and thinking level in the web UI.
  try {
    await ensureGeminiModelAndThinking();
  } catch (error) {
    await emit({
      event: 'error',
      message: String((error && error.message) || error),
    });
    return;
  }

  // Set up DOM stream collector on window.__lxGeminiStream.
  async function installGeminiStreamCollector(isEdit, targetIndexOverride) {
    await installDomMarkdown();
    const id = String(Date.now()) + '-' + String(Math.random());
    await js(`
    (() => {
      const existingResponses = Array.from(document.querySelectorAll('model-response'));
      const targetIndex = ${
        typeof targetIndexOverride === 'number'
          ? targetIndexOverride
          : isEdit
            ? EDIT_INDEX
            : FIRST_TURN
              ? 0
              : 'existingResponses.length'
      };
      const initialMr = ${isEdit ? 'existingResponses[targetIndex]' : 'null'};
      window.__lxGeminiStream = {
        runId: ${JSON.stringify(id)},
        queue: [],
        done: false,
        started: false,
        isEdit: ${isEdit ? 'true' : 'false'},
        editResetSeen: false,
        initialThinkText: '',
        initialTargetText: '',
        targetIndex,
        domThink: '',
        domText: '',
        imageUrls: [],
        lastSample: '',
        stableTicks: 0,
        imageWaitTicks: 0,
        pushDom(kind, current) {
          if (kind === 'thinking' && this.domText) return;
          const key = kind === 'thinking' ? 'domThink' : 'domText';
          const previous = this[key] || '';
          if (!current || current === previous) return;
          if (!previous) {
            this[key] = current;
            this.started = true;
            this.queue.push({ kind, delta: current });
            return;
          }
          if (current.startsWith(previous)) {
            const delta = current.slice(previous.length);
            this[key] = current;
            if (delta) {
              this.started = true;
              this.queue.push({ kind, delta });
            }
            return;
          }
          // Align the tail of previous near the end of current so mid-document
          // citation animations do not re-emit already streamed paragraphs.
          for (const len of [48, 32, 20, 12, 8, 5]) {
            if (previous.length < len) continue;
            const anchor = previous.slice(previous.length - len);
            const pos = current.lastIndexOf(anchor);
            if (pos >= 0 && pos + len >= current.length - 1024) {
              const delta = current.slice(pos + len);
              if (delta.length > 0 || current.length >= previous.length) {
                this[key] = current;
              }
              if (delta) {
                this.started = true;
                this.queue.push({ kind, delta });
              }
              return;
            }
          }
          // If the tail of current was already emitted in previous (e.g. the final
          // paragraph temporarily shrank while attaching citations), emit nothing and
          // preserve previous until the re-animation catches up.
          const tailLen = Math.min(20, current.length);
          if (tailLen >= 5 && previous.includes(current.slice(current.length - tailLen))) {
            return;
          }
          // Handle inline markdown delimiters stripped or closed near the streaming cursor.
          let lcp = 0;
          while (lcp < current.length && lcp < previous.length && current[lcp] === previous[lcp]) {
            lcp += 1;
          }
          if (previous.length - lcp <= 160) {
            const remPrev = previous.slice(lcp).replace(/^[*_~\\s\\x60]+/, '');
            if (remPrev.length === 0) {
              const delta = current.slice(lcp);
              this[key] = current;
              if (delta) {
                this.started = true;
                this.queue.push({ kind, delta });
              }
              return;
            }
            const idx = current.indexOf(remPrev, lcp);
            if (idx >= lcp && idx - lcp <= 24) {
              const delta = current.slice(idx + remPrev.length);
              this[key] = current;
              if (delta) {
                this.started = true;
                this.queue.push({ kind, delta });
              }
              return;
            }
          }
          if (current.length > previous.length) {
            this[key] = current;
          }
        },
        extractCleanText(root, selectorList, _stripSelectors, streaming) {
          if (!root) return '';
          let el = null;
          if (selectorList) {
            for (const sel of selectorList.split(',').map((s) => s.trim()).filter(Boolean)) {
              const found = root.querySelector(sel);
              if (found) {
                el = found;
                break;
              }
            }
          } else {
            el = root;
          }
          if (!el) return '';
          if (typeof window.__lxHtmlToMarkdown === 'function') {
            return window.__lxHtmlToMarkdown(el, { streaming: Boolean(streaming) });
          }
          return (el.textContent || '').replace(/\\r\\n/g, '\\n').trim();
        },
        pollDom() {
          const responses = Array.from(document.querySelectorAll('model-response'));
          const mr = responses[this.targetIndex];
          const stopBtn = document.querySelector(
            'button[aria-label*="停止"], button[aria-label*="Stop"], button.stop-button, .blue-circle.stop-icon'
          );
          const announcerBusy = mr
            ? Boolean(mr.querySelector('[aria-busy="true"]'))
            : false;
          const isGenerating = Boolean(stopBtn) || announcerBusy;
          if (this.isEdit && !this.editResetSeen) {
            if (!mr) {
              this.editResetSeen = true;
              this.domThink = '';
              this.domText = '';
              this.started = false;
              return;
            }
            const curThink = this.extractCleanText(
              mr,
              'model-thoughts .thoughts-content, model-thoughts, thinking-overlay .thoughts-content, thinking-overlay',
              'button, mat-icon, .cdk-visually-hidden',
              false
            );
            const curBody = this.extractCleanText(
              mr,
              'message-content .markdown, message-content',
              '.cdk-visually-hidden, source-footnote, sources-carousel-inline, sources-list, button, mat-icon',
              false
            );
            if (
              isGenerating ||
              curBody !== this.initialTargetText ||
              curThink !== this.initialThinkText
            ) {
              // 旧回答可能仍在 DOM 中：清空已采集文本并跳过本帧，避免把旧回答当作新 delta 重发，
              // 也避免 domText 停留在旧长度导致完成判定永远追不上。
              this.editResetSeen = true;
              this.domThink = '';
              this.domText = '';
              this.started = false;
              this.lastSample = '';
              this.stableTicks = 0;
              this.imageWaitTicks = 0;
              return;
            }
            return;
          }
          if (isGenerating) {
            this.started = true;
          }
          if (!mr) {
            return;
          }
          const bodyText = this.extractCleanText(
            mr,
            'message-content .markdown, message-content',
            '.cdk-visually-hidden, source-footnote, sources-carousel-inline, sources-list, button, mat-icon',
            isGenerating
          );
          const thinkStreaming = isGenerating && !bodyText && !this.domText;
          const thinkText = this.extractCleanText(
            mr,
            'model-thoughts .thoughts-content, thinking-overlay .thoughts-content, model-thoughts, thinking-overlay',
            'button, mat-icon, .cdk-visually-hidden',
            thinkStreaming
          );
          if (thinkText) this.pushDom('thinking', thinkText);
          if (bodyText) this.pushDom('text', bodyText);
          const imgEls = Array.from(
            mr.querySelectorAll('generated-image img, single-image img, .generated-images img')
          );
          const loadedImgs = imgEls.filter((img) => {
            const u = (img.currentSrc || img.src || '').trim();
            return (
              /^(https?:|blob:)/i.test(u) &&
              img.complete &&
              img.naturalWidth > 0
            );
          });
          const imageUrls = Array.from(
            new Set(loadedImgs.map((img) => (img.currentSrc || img.src || '').trim()))
          );
          this.imageUrls = imageUrls;
          const hasImageContainer = Boolean(
            mr.querySelector('generated-image, single-image, .generated-images')
          );
          const allImagesLoaded = imgEls.length > 0 && loadedImgs.length >= imgEls.length;
          if (hasImageContainer && !allImagesLoaded) {
            this.imageWaitTicks += 1;
          } else if (allImagesLoaded) {
            this.imageWaitTicks = 0;
          }
          // 同一轮多图必须等全部加载完成；坏图最多等 250 ticks（约 15s），
          // 不能让它拖满 300s 的整轮超时。
          const pendingImage =
            hasImageContainer &&
            (imgEls.length === 0 || loadedImgs.length < imgEls.length) &&
            this.imageWaitTicks < 250;
          if (pendingImage) {
            this.started = true;
          }

          const sample = thinkText + '\\n---\\n' + bodyText + '\\n---\\n' + imageUrls.join('\\n');
          // 生成停止后引用重排可能让 bodyText 暂时短于已流出的 domText：
          // 文本稳定 14 ticks 后放行，避免 caughtUp 永远为 false。
          const caughtUp =
            bodyText.length >= (this.domText || '').length ||
            (!isGenerating && this.stableTicks >= 14);
          const hasOutput =
            bodyText.length > 0 || thinkText.length > 0 || imageUrls.length > 0;
          if ((this.started || hasOutput) && !isGenerating && !pendingImage) {
            if (sample === this.lastSample && hasOutput) {
              this.stableTicks += 1;
              if (caughtUp && this.stableTicks >= 10) {
                this.done = true;
              }
            } else {
              this.lastSample = sample;
              this.stableTicks = 0;
            }
          } else {
            this.lastSample = sample;
            this.stableTicks = 0;
          }
        },
      };
      if (initialMr) {
        window.__lxGeminiStream.initialThinkText = window.__lxGeminiStream.extractCleanText(
          initialMr,
          'model-thoughts .thoughts-content, model-thoughts, thinking-overlay .thoughts-content, thinking-overlay',
          'button, mat-icon, .cdk-visually-hidden'
        );
        window.__lxGeminiStream.initialTargetText = window.__lxGeminiStream.extractCleanText(
          initialMr,
          'message-content .markdown, message-content',
          '.cdk-visually-hidden, source-footnote, sources-carousel-inline, sources-list, button, mat-icon'
        );
      }
      return true;
    })()
  `);
    return id;
  }

  let runId = await installGeminiStreamCollector(EDIT_INDEX >= 0, null);

  // Submit either via inline edit (/rewind) or normal composer input.
  await ensureTaskSpaceControl();
  let submittedViaEdit = false;
  if (EDIT_INDEX >= 0) {
    const editCheck = await js(`
      (() => {
        const queries = Array.from(document.querySelectorAll('user-query'));
        const target = queries[${EDIT_INDEX}];
        if (!target) return { status: 'missing_turn' };
        const expected = ${JSON.stringify(
          FILES.concat(KEEP_FILES)
        )}
          .map((p) => String(p).split(/[\\\\/]/).pop().toLowerCase())
          .sort();
        const existing = Array.from(
          target.querySelectorAll(
            'user-query-file-preview button[aria-label], .file-preview-container button[aria-label]'
          )
        )
          .map((el) => (el.getAttribute('aria-label') || '').trim().toLowerCase())
          .filter(Boolean)
          .sort();
        const sameAttachments =
          existing.length === expected.length &&
          existing.every((name, idx) => name === expected[idx]);
        if (!sameAttachments) {
          return { status: 'attachments_changed' };
        }
        target.scrollIntoView({ block: 'center' });
        const editBtn = target.querySelector(
          'button[aria-label="修改"], button[aria-label*="修改"], button[aria-label*="Edit"]'
        );
        if (!editBtn) return { status: 'no_button' };
        editBtn.click();
        return { status: 'clicked' };
      })()
    `).catch(() => ({ status: 'error' }));

    if (editCheck && editCheck.status === 'clicked') {
      await new Promise((r) => setTimeout(r, 350));
      const filledEdit = await js(`
        (() => {
          const queries = Array.from(document.querySelectorAll('user-query'));
          const target = queries[${EDIT_INDEX}] || document;
          const desired = ${JSON.stringify(PROMPT)};
          const editable = target.querySelector('.ql-editor[contenteditable="true"], [contenteditable="true"]');
          if (editable) {
            const currentText = (editable.innerText || '').replace(/\\u200b/g, '').trim();
            const nextText = currentText === desired.trim() ? desired + '\\u200b' : desired;
            editable.focus();
            document.execCommand('selectAll', false, null);
            document.execCommand('insertText', false, nextText);
            editable.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
          }
          const textarea = target.querySelector('textarea') || document.querySelector('user-query textarea');
          if (textarea) {
            const currentText = (textarea.value || '').replace(/\\u200b/g, '').trim();
            const nextText = currentText === desired.trim() ? desired + '\\u200b' : desired;
            textarea.focus();
            const setter = Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, 'value')?.set;
            if (setter) setter.call(textarea, nextText);
            else textarea.value = nextText;
            textarea.dispatchEvent(new Event('input', { bubbles: true }));
            return true;
          }
          return false;
        })()
      `).catch(() => false);

      if (filledEdit) {
        const updateDeadline = Date.now() + 4000;
        while (Date.now() < updateDeadline) {
          await new Promise((r) => setTimeout(r, 150));
          const clickedUpdate = await js(`
            (() => {
              const queries = Array.from(document.querySelectorAll('user-query'));
              const target = queries[${EDIT_INDEX}] || document;
              const buttons = Array.from(target.querySelectorAll('button'));
              const submitBtn = buttons.find((b) => {
                const t = (b.innerText || b.getAttribute('aria-label') || '').trim().toLowerCase();
                return t === '更新' || t === 'update' || t.includes('更新') || t.includes('update');
              });
              if (!submitBtn || submitBtn.disabled || submitBtn.getAttribute('aria-disabled') === 'true') {
                return false;
              }
              submitBtn.click();
              return true;
            })()
          `).catch(() => false);
          if (clickedUpdate) {
            submittedViaEdit = true;
            break;
          }
        }
      }
      if (!submittedViaEdit) {
        await emit({ event: 'error', message: 'Failed to submit edited Gemini prompt' });
        return;
      }
    } else if (editCheck && editCheck.status === 'attachments_changed') {
      if (EDIT_INDEX === 0) {
        if (KEEP_FILES.length > 0) {
          await emit({
            event: 'error',
            message:
              'Gemini /rewind cannot keep previous cloud attachments in a fresh turn; re-attach local files or use /new',
          });
          return;
        }
        // 第 0 轮允许以“新云端会话”承载新的本地附件集合；重载后需重同步模型并重挂采集器。
        await ensureFreshChat();
        await ensureGeminiModelAndThinking();
        runId = await installGeminiStreamCollector(false, 0);
      } else {
        // Gemini 的原地编辑只改文本，不能增删历史轮次附件；显式拒绝，避免本地与云端分叉。
        await emit({
          event: 'error',
          message:
            'Gemini /rewind cannot change attachments of an earlier turn; use /new or send without --file/--keep-file',
        });
        return;
      }
    } else if (editCheck && editCheck.status === 'missing_turn') {
      if (KEEP_FILES.length > 0) {
        await emit({
          event: 'error',
          message:
            'Gemini /rewind cannot keep previous cloud attachments when starting a new turn; re-attach local files or use /new',
        });
        return;
      }
      if (EDIT_INDEX === 0) {
        await ensureFreshChat();
        await ensureGeminiModelAndThinking();
        runId = await installGeminiStreamCollector(false, 0);
      } else {
        await js(`
          (() => {
            if (window.__lxGeminiStream) {
              const existing = document.querySelectorAll('model-response').length;
              window.__lxGeminiStream.isEdit = false;
              window.__lxGeminiStream.targetIndex = existing;
            }
          })()
        `).catch(() => {});
      }
    } else {
      await emit({ event: 'error', message: 'Gemini edit button not found for /rewind' });
      return;
    }
  }
  if (!submittedViaEdit) {
    await syncContainerAttachments();
    const filled = await js(`
      (() => {
        const editor = document.querySelector('.ql-editor[contenteditable="true"], rich-textarea [contenteditable="true"]');
        if (editor) {
          editor.focus();
          document.execCommand('selectAll', false, null);
          if (${JSON.stringify(PROMPT)}) {
            document.execCommand('insertText', false, ${JSON.stringify(PROMPT)});
          } else {
            document.execCommand('delete', false, null);
          }
          editor.dispatchEvent(new Event('input', { bubbles: true }));
          return true;
        }
        const textarea = document.querySelector('textarea');
        if (textarea) {
          textarea.focus();
          const setter = Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, 'value')?.set;
          if (setter) setter.call(textarea, ${JSON.stringify(PROMPT)});
          else textarea.value = ${JSON.stringify(PROMPT)};
          textarea.dispatchEvent(new Event('input', { bubbles: true }));
          return true;
        }
        return false;
      })()
    `).catch(() => false);
    if (!filled) {
      await emit({ event: 'error', message: 'Gemini prompt input not found' });
      return;
    }
    const sendDeadline = Date.now() + 6000;
    let sent = false;
    while (Date.now() < sendDeadline) {
      const attempt = await js(String.raw`
        (() => {
          const sendBtn = Array.from(
            document.querySelectorAll('gem-icon-button.send-button button, button.send-button, button[aria-label*="发送"], button[aria-label*="Send"]')
          ).find((b) => !b.disabled && b.getAttribute('aria-disabled') !== 'true');
          if (sendBtn) {
            sendBtn.click();
            return true;
          }
          return false;
        })()
      `).catch(() => false);
      await new Promise((r) => setTimeout(r, 200));
      const cleared = await js(String.raw`
        (() => {
          const editor = document.querySelector('.ql-editor[contenteditable="true"], rich-textarea [contenteditable="true"]');
          const textEmpty = !editor || editor.classList.contains('ql-blank') || !(editor.innerText || '').trim();
          const chips = document.querySelectorAll('uploader-file-preview').length;
          const stopBtn = Boolean(
            document.querySelector('button[aria-label*="停止"], button[aria-label*="Stop"], button.stop-button, .blue-circle.stop-icon')
          );
          return stopBtn || (textEmpty && chips === 0);
        })()
      `).catch(() => false);
      if (cleared) {
        sent = true;
        break;
      }
      if (attempt) {
        sent = true;
      }
    }
    if (!sent) {
      await emit({ event: 'error', message: 'Gemini send button not available' });
      return;
    }
  }

  const deadline = Date.now() + 300000;
  let lastHeartbeat = Date.now();
  while (Date.now() < deadline && !STREAM_ABORTED) {
    await ensureTaskSpaceControl();
    const batch = await js(`
      (() => {
        const s = window.__lxGeminiStream;
        if (!s || s.runId !== ${JSON.stringify(runId)}) return { items: [], done: true, superseded: true };
        s.pollDom();
        return {
          items: s.queue.splice(0, s.queue.length),
          done: s.done,
          imageUrls: s.imageUrls || [],
          turnNum: (s.targetIndex || 0) + 1,
          hadText: Boolean(s.domText && s.domText.trim()),
          superseded: false,
        };
      })()
    `).catch(() => ({ items: [], done: false, superseded: false }));

    if (batch && batch.superseded) {
      return;
    }

    if (batch && Array.isArray(batch.items) && batch.items.length > 0) {
      lastHeartbeat = Date.now();
      const events = [];
      for (const item of batch.items) {
        if (item.kind === 'thinking' && item.delta) {
          events.push({ event: 'thinking', delta: item.delta });
        } else if (item.kind === 'text' && item.delta) {
          events.push({ event: 'text', delta: item.delta });
        }
      }
      await emitMany(events);
    } else if (Date.now() - lastHeartbeat >= 1000) {
      lastHeartbeat = Date.now();
      if (!(await checkStreamAlive())) {
        return;
      }
    }

    if (batch && batch.done) {
      let sessionMeta = null;
      const metaDeadline = Date.now() + 1800;
      while (Date.now() < metaDeadline) {
        sessionMeta = await js(String.raw`
          (() => {
            const m = location.pathname.match(/\/app\/([a-zA-Z0-9_-]{8,})/);
            if (!m) return null;
            const id = m[1];
            const link = Array.from(
              document.querySelectorAll('a.gem-nav-list-item[href^="/app/"], a[href^="/app/"]')
            ).find((a) => (a.getAttribute('href') || '').startsWith('/app/' + id));
            let title = link
              ? (link.innerText || link.getAttribute('aria-label') || '').trim().replace(/\s+/g, ' ')
              : '';
            if (!title) {
              const docTitle = (document.title || '').replace(/\s*-\s*Google Gemini$/i, '').trim();
              if (docTitle && docTitle !== 'Google Gemini' && docTitle !== 'Gemini') {
                title = docTitle;
              }
            }
            return { id, title };
          })()
        `).catch(() => null);
        if (sessionMeta && sessionMeta.id && sessionMeta.title) {
          break;
        }
        await new Promise((r) => setTimeout(r, 250));
      }
      const resolvedSid = (sessionMeta && sessionMeta.id) || SESSION_ID || 'temp';
      if (Array.isArray(batch.imageUrls) && batch.imageUrls.length > 0) {
        const targetIdx = Math.max(0, (batch.turnNum || 1) - 1);
        const imageItems = await js(`
          (() => {
            const responses = Array.from(document.querySelectorAll('model-response'));
            const mr = responses[${targetIdx}] || responses[responses.length - 1];
            if (!mr) return [];
            const out = [];
            const seen = new Set();
            mr.querySelectorAll('generated-image img, single-image img, .generated-images img').forEach((img) => {
              const u = (img.currentSrc || img.src || '').trim();
              if (!u || seen.has(u)) return;
              seen.add(u);
              let dataUrl = '';
              if (u.startsWith('blob:') && img.complete && img.naturalWidth > 0) {
                try {
                  const c = document.createElement('canvas');
                  c.width = img.naturalWidth;
                  c.height = img.naturalHeight;
                  c.getContext('2d').drawImage(img, 0, 0);
                  dataUrl = c.toDataURL('image/webp', 0.92);
                } catch (_) {}
              }
              out.push({ previewUrl: u, dataUrl });
            });
            return out;
          })()
        `).catch(() => batch.imageUrls);
        const saved = await saveGeneratedImages(
          'gemini',
          'ai-web-gm-',
          resolvedSid,
          batch.turnNum || 1,
          Array.isArray(imageItems) && imageItems.length > 0 ? imageItems : batch.imageUrls,
          true
        );
        if (!batch.hadText && saved.length > 0) {
          await emit({
            event: 'text',
            delta:
              saved.length === 1
                ? 'Generated image'
                : 'Generated ' + saved.length + ' images',
          });
        }
        for (const img of saved) {
          await emit({
            event: 'image',
            label: img.label,
            path: img.path || '',
            original_url: img.original_url || '',
            preview_url: img.preview_url || '',
            file_stem: img.file_stem || '',
          });
        }
      }
      if (sessionMeta && sessionMeta.id) {
        await emit({
          event: 'session',
          id: sessionMeta.id,
          title: sessionMeta.title || null,
        });
      }
      await emit({ event: 'done' });
      return;
    }

    await new Promise((r) => setTimeout(r, 60));
  }

  await emit({ event: 'error', message: 'Gemini stream timed out' });
}

try {
  await main();
} catch (error) {
  const raw = String((error && error.message) || error || 'Gemini web driver error');
  const firstLine = raw.split('\n').map((s) => s.trim()).find(Boolean) || raw;
  await emit({ event: 'error', message: firstLine });
}

// DeepSeek web driver shared helpers, attachment sync, and session management actions.
//
// Prepended before `deepseek_script.js` by `src/event/chat/web.rs`.

const PREFIX = '@@LX_AI_WEB@@';
const SPACE = 'lx-tui-ai-web-deepseek';
const HOME = 'https://chat.deepseek.com';
const SIGN_IN = 'https://chat.deepseek.com/sign_in';
const PARAMS = typeof __LX_PARAMS === 'object' && __LX_PARAMS !== null ? __LX_PARAMS : {};
const ACTION = PARAMS.action || 'chat';
const THINKING = PARAMS.thinking || 'deepthink';
const PROMPT = PARAMS.prompt || '';
const FILES = Array.isArray(PARAMS.files) ? PARAMS.files : [];
const KEEP_FILES = Array.isArray(PARAMS.keepFiles) ? PARAMS.keepFiles : [];
const FIRST_TURN = Boolean(PARAMS.firstTurn);
const STREAM_URL = PARAMS.streamUrl || '';
const SESSION_ID = PARAMS.sessionId || '';
const TITLE = PARAMS.title || '';
const EDIT_INDEX = typeof PARAMS.editIndex === 'number' ? PARAMS.editIndex : -1;

let STREAM_ABORTED = false;

async function emitMany(objs) {
  if (!objs || objs.length === 0 || STREAM_ABORTED) return;
  const payload = objs.map((obj) => PREFIX + JSON.stringify(obj) + '\n').join('');
  if (STREAM_URL) {
    try {
      await fetch(STREAM_URL, { method: 'POST', body: payload });
      return;
    } catch (_) {
      STREAM_ABORTED = true;
      return;
    }
  }
  process.stdout.write(payload);
}

async function emit(obj) {
  await emitMany([obj]);
}

async function checkStreamAlive() {
  if (!STREAM_URL || STREAM_ABORTED) return !STREAM_ABORTED;
  try {
    await fetch(STREAM_URL, { method: 'POST', body: '' });
    return true;
  } catch (_) {
    STREAM_ABORTED = true;
    return false;
  }
}

async function reclaimSpaceTarget(target) {
  if (!target || !target.ownership || target.ownership === 'agent') return false;
  if (target.ownership === 'agentDelegatedToUser') {
    await takeOverTaskSpace(target.id).catch(async () => {
      await claimTaskSpace(target.id).catch(() => {});
    });
  } else {
    await claimTaskSpace(target.id).catch(async () => {
      await takeOverTaskSpace(target.id).catch(() => {});
    });
  }
  return true;
}

async function activateTaskSpace() {
  const spaces = await listTaskSpaces().catch(() => []);
  const target = Array.isArray(spaces)
    ? spaces.find((s) => s && (s.name === SPACE || s.taskId === SPACE))
    : null;
  if (target) {
    await reclaimSpaceTarget(target);
  }
  await useOrCreateTaskSpace(SPACE);
}

async function ensureTaskSpaceControl() {
  const spaces = await listTaskSpaces().catch(() => []);
  const target = Array.isArray(spaces)
    ? spaces.find((s) => s && (s.name === SPACE || s.taskId === SPACE))
    : null;
  if (target && target.ownership && target.ownership !== 'agent') {
    await reclaimSpaceTarget(target);
  }
  await useOrCreateTaskSpace(SPACE).catch(() => {});
}

async function ensureFreshChat() {
  const alreadyFresh = await js(`
    location.pathname === '/' && document.querySelectorAll('[data-virtual-list-item-key]').length === 0
  `).catch(() => false);
  if (alreadyFresh) return;

  const clicked = await js(`
    (() => {
      const candidates = Array.from(
        document.querySelectorAll('[tabindex="0"], button, a, [role="button"], div, span'),
      ).filter((el) => {
        const label = (el.innerText || '').trim();
        return label === '开启新对话' || label === '新对话' || label === 'New chat';
      });
      const clickable = candidates.find((el) => {
        const pk = Object.keys(el).find((k) => k.startsWith('__reactProps'));
        return pk && el[pk] && typeof el[pk].onClick === 'function';
      }) || candidates[candidates.length - 1];
      if (!clickable) return false;
      const pk = Object.keys(clickable).find((k) => k.startsWith('__reactProps'));
      if (pk && clickable[pk] && typeof clickable[pk].onClick === 'function') {
        clickable[pk].onClick({ stopPropagation() {}, preventDefault() {} });
      } else {
        clickable.click();
      }
      return true;
    })()
  `).catch(() => false);

  if (clicked) {
    await new Promise((r) => setTimeout(r, 250));
  }

  const nowFresh = await js(`
    location.pathname === '/' && document.querySelectorAll('[data-virtual-list-item-key]').length === 0
  `).catch(() => false);
  if (!nowFresh) {
    await openOrReuseTab(HOME, { wait: true, timeout: 25 });
  }
}

async function ensureDeepSeekComposer() {
  // DeepSeek 是 React 应用：标签页 URL 和登录态可能先于输入框挂载，
  // 冷启动/慢网络下直接读取 composer 会误报 "DeepSeek composer not found"。
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    const ready = await js(
      `Boolean(document.querySelector('textarea[name="search"]') || document.querySelector('textarea'))`
    ).catch(() => false);
    if (ready) return true;
    await new Promise((r) => setTimeout(r, 200));
  }
  return false;
}

async function syncContainerAttachments(inEditBox) {
  const cleanupResult = await js(`
    (() => {
      const editArea = document.querySelector('textarea[name="user query"]');
      const scope = ${inEditBox ? '(editArea ? editArea.closest("[data-virtual-list-item-key]") : null)' : 'document'};
      if (!scope) return { closedCount: 0, keptCount: 0 };
      const items = Array.from(scope.querySelectorAll('.ds-animated-size-item')).filter(
        (el) => !(${inEditBox ? 'false' : 'true'} && el.closest('[data-virtual-list-item-key]')),
      );
      const remainingKeep = ${inEditBox ? JSON.stringify(KEEP_FILES) : '[]'}.slice();
      let closedCount = 0;
      let keptCount = 0;
      for (const item of items) {
        const img = item.querySelector('img[alt]');
        const name = img
          ? (img.getAttribute('alt') || '').trim()
          : (((item.innerText || '').split('\\n')[0] || '').trim());
        const keepIdx = remainingKeep.indexOf(name);
        if (${inEditBox ? 'true' : 'false'} && name && keepIdx !== -1) {
          remainingKeep.splice(keepIdx, 1);
          keptCount += 1;
          continue;
        }
        const closeBtns = Array.from(item.querySelectorAll('[tabindex="0"]')).filter((el) =>
          el.querySelector('svg[viewBox="0 0 14 14"]'),
        );
        for (const btn of closeBtns) {
          const pk = Object.keys(btn).find((k) => k.startsWith('__reactProps'));
          if (pk && btn[pk] && typeof btn[pk].onClick === 'function') {
            btn[pk].onClick({ stopPropagation() {}, preventDefault() {} });
          } else {
            btn.click();
          }
          closedCount += 1;
        }
      }
      return { closedCount, keptCount };
    })()
  `).catch(() => ({ closedCount: 0, keptCount: 0 }));

  const keptCount = (cleanupResult && cleanupResult.keptCount) || 0;
  if (cleanupResult && cleanupResult.closedCount > 0) {
    const clearDeadline = Date.now() + 3000;
    while (Date.now() < clearDeadline) {
      await new Promise((r) => setTimeout(r, 80));
      const remaining = await js(`
        (() => {
          const editArea = document.querySelector('textarea[name="user query"]');
          const scope = ${inEditBox ? '(editArea ? editArea.closest("[data-virtual-list-item-key]") : null)' : 'document'};
          if (!scope) return 0;
          return Array.from(scope.querySelectorAll('.ds-animated-size-item')).filter(
            (el) => !(${inEditBox ? 'false' : 'true'} && el.closest('[data-virtual-list-item-key]')),
          ).length;
        })()
      `).catch(() => 0);
      if (remaining <= keptCount) break;
    }
  }

  if (!FILES || FILES.length === 0) return;

  const doc = await cdp('DOM.getDocument', { depth: -1 });
  const rootId = doc && doc.root && doc.root.nodeId;
  if (!rootId) throw new Error('Failed to inspect DeepSeek DOM for file upload');
  const selector = inEditBox ? '[data-virtual-list-item-key] input[type="file"]' : 'input[type="file"]';
  const queried = await cdp('DOM.querySelectorAll', { nodeId: rootId, selector });
  const nodeIds = (queried && queried.nodeIds) || [];
  const targetNodeId = inEditBox ? nodeIds[0] : nodeIds[nodeIds.length - 1];
  if (!targetNodeId) throw new Error('DeepSeek file upload input not found');
  await cdp('DOM.setFileInputFiles', { nodeId: targetNodeId, files: FILES });

  const expectedCount = keptCount + FILES.length;
  const knownNames = [
    ...KEEP_FILES,
    ...FILES.map((p) => String(p).split(/[\\\\/]/).pop() || ''),
  ].filter(Boolean);

  const uploadDeadline = Date.now() + 30000;
  while (Date.now() < uploadDeadline) {
    await new Promise((r) => setTimeout(r, 150));
    const status = await js(`
      (() => {
        const editArea = document.querySelector('textarea[name="user query"]');
        const scope = ${inEditBox ? '(editArea ? editArea.closest("[data-virtual-list-item-key]") : null)' : 'document'};
        if (!scope) return { count: 0, uploading: true, error: null };
        const items = Array.from(scope.querySelectorAll('.ds-animated-size-item')).filter(
          (el) => !(${inEditBox ? 'false' : 'true'} && el.closest('[data-virtual-list-item-key]')),
        );
        if (items.length < ${expectedCount}) return { count: items.length, uploading: true, error: null };
        const known = ${JSON.stringify(knownNames)};
        let uploading = false;
        let error = null;
        for (const item of items) {
          let statusText = (item.innerText || '').trim();
          for (const name of known) {
            if (name) statusText = statusText.split(name).join(' ');
          }
          const fk = Object.keys(item).find(
            (k) => k.startsWith('__reactFiber') || k.startsWith('__reactInternalInstance')
          );
          const childProps =
            fk &&
            item[fk] &&
            item[fk].memoizedProps &&
            item[fk].memoizedProps.children &&
            item[fk].memoizedProps.children.props;
          const fileObj = childProps && childProps.file;
          const snapObj = childProps && childProps.snapshot;
          if (
            snapObj &&
            ((snapObj.fileErrorState && snapObj.fileErrorState.hasError) ||
              (snapObj.fileUploadInfo && snapObj.fileUploadInfo.failed))
          ) {
            error = String((fileObj && fileObj.errorCode) || statusText || 'upload failed').trim();
            break;
          }
          if (fileObj && fileObj.status && /FAIL|ERROR|REJECT/i.test(String(fileObj.status))) {
            error = String(fileObj.errorCode || fileObj.status);
            break;
          }
          if (/上传失败|解析失败|不支持|超出|过大|upload failed|parse failed|unsupported|exceed/i.test(statusText)) {
            error = statusText.replace(/\\s+/g, ' ').trim();
            break;
          }
          if (
            (snapObj && snapObj.fileUploadInfo && snapObj.fileUploadInfo.isUploading) ||
            (fileObj && fileObj.status !== 'SUCCESS') ||
            /上传中|解析中|uploading|parsing/i.test(statusText) ||
            item.querySelector('svg[viewBox="0 0 20 20"][role="img"]')
          ) {
            uploading = true;
          }
        }
        return { count: items.length, uploading, error };
      })()
    `).catch(() => ({ count: 0, uploading: true, error: null }));
    if (status.error) throw new Error('File upload rejected by DeepSeek: ' + status.error);
    if (status.count >= expectedCount && !status.uploading) {
      await new Promise((r) => setTimeout(r, 100));
      return;
    }
  }
  throw new Error('Timed out waiting for DeepSeek file upload');
}

async function syncDeepSeekThinking() {
  const toggledDeepThink = await js(`
    (() => {
      const wantDeepThink = ${JSON.stringify(THINKING)} !== 'off';
      const btn = Array.from(document.querySelectorAll('.ds-toggle-button')).find((el) => {
        const label = (el.innerText || '').trim();
        return label === '深度思考' || label === 'DeepThink';
      });
      if (!btn) return false;
      const isSelected = btn.className.includes('ds-toggle-button--selected');
      if (isSelected !== wantDeepThink) {
        btn.click();
        return true;
      }
      return false;
    })()
  `).catch(() => false);
  if (toggledDeepThink) {
    await new Promise((r) => setTimeout(r, 300));
  }
}

async function stopDeepSeekGeneration(waitMs = 2500) {
  const clicked = await js(String.raw`
    (() => {
      const isVisible = (el) => {
        if (!el) return false;
        if (el.disabled || el.getAttribute('aria-disabled') === 'true') return false;
        return el.getClientRects && el.getClientRects().length > 0;
      };
      const clickReact = (el) => {
        if (!el) return false;
        const pk = Object.keys(el).find((k) => k.startsWith('__reactProps'));
        if (pk && el[pk] && typeof el[pk].onClick === 'function') {
          el[pk].onClick({ stopPropagation() {}, preventDefault() {} });
        } else {
          el.click();
        }
        return true;
      };
      const stopIconBtn =
        document.querySelector('.ds-button--primary .ds-icon-stop')?.closest('button, [role="button"], .ds-button')
        || document.querySelector('.ds-icon-stop')?.closest('button, [role="button"], .ds-button');
      const labelled = Array.from(document.querySelectorAll('button, [role="button"], .ds-button')).find((el) => {
        if (!isVisible(el)) return false;
        const text = ((el.getAttribute('aria-label') || '') + ' ' + (el.title || '')).trim();
        if (!text) return false;
        if (/speaking|listening|audio|playback|朗读|语音/i.test(text)) return false;
        return /\bstop\b/i.test(text) || text.includes('停止');
      });
      const button = (isVisible(stopIconBtn) ? stopIconBtn : null) || labelled;
      return clickReact(button);
    })()
  `).catch(() => false);
  if (!clicked) {
    const stillGenerating = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
    return !stillGenerating;
  }
  const deadline = Date.now() + waitMs;
  while (Date.now() < deadline) {
    const stillGenerating = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
    if (!stillGenerating) return true;
    await new Promise((r) => setTimeout(r, 120));
  }
  const stillGenerating = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
  return !stillGenerating;
}

async function ensureDeepSeekIdle() {
  const busy = await js(`Boolean(document.querySelector('.ds-icon-stop'))`).catch(() => false);
  if (!busy) return;
  const settled = await stopDeepSeekGeneration(4000);
  if (!settled) {
    throw new Error('DeepSeek is still generating; wait a moment and retry');
  }
  await new Promise((r) => setTimeout(r, 150));
}

async function waitDeepSeekHistoryReady(minUserTurns) {
  const deadline = Date.now() + 3500;
  let prevTotal = -1;
  let stable = 0;
  while (Date.now() < deadline) {
    const counts = await js(String.raw`
      (() => {
        const items = Array.from(document.querySelectorAll('[data-virtual-list-item-key]'));
        const isUserItem = (el) => {
          if (el.querySelector('.ds-markdown, .ds-think-content, .ds-message-feedback, .ds-icon-regenerate, .ds-loading, [class*="assistant"]')) {
            return false;
          }
          const hasText = Boolean((el.innerText || '').trim());
          const hasMedia = Boolean(el.querySelector('img, .ds-animated-size-item'));
          return hasText || hasMedia;
        };
        const users = items.filter(isUserItem).length;
        return { total: items.length, users };
      })()
    `).catch(() => null);
    if (counts && counts.users >= minUserTurns) {
      return;
    }
    const total = counts ? counts.total : -1;
    if (total > 0 && total === prevTotal) {
      stable += 1;
      if (stable >= 3) return;
    } else {
      stable = 0;
      prevTotal = total;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
}

async function tryOpenDeepSeekEdit(editIndex) {
  return await js(`
    (() => {
      const items = Array.from(document.querySelectorAll('[data-virtual-list-item-key]'));
      const isUserItem = (el) => {
        if (el.querySelector('.ds-markdown, .ds-think-content, .ds-message-feedback, .ds-icon-regenerate, .ds-loading, [class*="assistant"]')) {
          return false;
        }
        const hasText = Boolean((el.innerText || '').trim());
        const hasMedia = Boolean(el.querySelector('img, .ds-animated-size-item'));
        return hasText || hasMedia;
      };
      const userItems = items.filter(isUserItem);
      const target = userItems[${editIndex}];
      if (!target) return { status: 'missing_turn' };
      const btns = Array.from(target.querySelectorAll('.ds-button, button, [role="button"]'));
      const labelledEdit = btns.find((el) => {
        const label = ((el.getAttribute('aria-label') || '') + ' ' + (el.title || '') + ' ' + (el.innerText || '')).trim();
        return /\bedit\b/i.test(label) || label.includes('编辑') || label.includes('修改');
      });
      const editBtn = labelledEdit || (btns.length >= 2 ? btns[1] : null);
      if (!editBtn) return { status: 'no_button' };
      const propKey = Object.keys(editBtn).find((k) => k.startsWith('__reactProps'));
      if (propKey && editBtn[propKey] && typeof editBtn[propKey].onClick === 'function') {
        editBtn[propKey].onClick({ stopPropagation() {}, preventDefault() {} });
      } else {
        editBtn.click();
      }
      return { status: 'clicked' };
    })()
  `).catch(() => ({ status: 'error' }));
}

async function runNonChatAction(currentUrl) {
  if (ACTION === 'new') {
    await ensureFreshChat();
    await emit({ event: 'done' });
    return;
  }

  if (ACTION === 'stop') {
    await stopDeepSeekGeneration(2500);
    await emit({ event: 'done' });
    return;
  }

  if (ACTION === 'list_sessions') {
    const items = await js(String.raw`
      (async () => {
        const tokenObj = JSON.parse(localStorage.getItem('userToken') || '{}');
        const token = tokenObj.value || '';
        const res = await fetch('/api/v0/chat_session/fetch_page?lte_cursor.pinned=false', {
          headers: { authorization: 'Bearer ' + token },
        });
        if (!res.ok) throw new Error('HTTP ' + res.status);
        const resp = await res.json();
        const biz = resp && resp.data && resp.data.biz_data;
        if (!biz || !Array.isArray(biz.chat_sessions)) {
          throw new Error('Invalid DeepSeek session list response');
        }
        return biz.chat_sessions.map((s) => ({
          id: String(s.id || ''),
          title: String(s.title || 'New chat'),
          updated_at_ms: Math.round(Number(s.updated_at || 0) * 1000),
        })).filter((s) => s.id);
      })()
    `);
    await emit({ event: 'sessions', items: Array.isArray(items) ? items : [] });
    await emit({ event: 'done' });
    return;
  }

  if (ACTION === 'load_session') {
    if (!SESSION_ID) {
      await emit({ event: 'error', message: 'missing session id' });
      return;
    }
    await openOrReuseTab(HOME + '/a/chat/s/' + SESSION_ID, { wait: true, timeout: 25 });
    const loaded = await js(`
      (async () => {
        const sessionId = ${JSON.stringify(SESSION_ID)};
        const tokenObj = JSON.parse(localStorage.getItem('userToken') || '{}');
        const token = tokenObj.value || '';
        const headers = { authorization: 'Bearer ' + token };
        const [historyHttp, pageHttp] = await Promise.all([
          fetch('/api/v0/chat/history_messages?chat_session_id=' + encodeURIComponent(sessionId), { headers }),
          fetch('/api/v0/chat_session/fetch_page?lte_cursor.pinned=false', { headers }).catch(() => null),
        ]);
        if (!historyHttp || !historyHttp.ok) {
          throw new Error('Failed to fetch DeepSeek session history');
        }
        const historyResp = await historyHttp.json();
        const historyBiz = historyResp && historyResp.data && historyResp.data.biz_data;
        if (!historyBiz || !Array.isArray(historyBiz.chat_messages)) {
          throw new Error('Invalid DeepSeek session history payload');
        }
        const pageResp = pageHttp && pageHttp.ok ? await pageHttp.json().catch(() => null) : null;
        const rawMessages = historyBiz.chat_messages;
        const sessions = (pageResp && pageResp.data && pageResp.data.biz_data && pageResp.data.biz_data.chat_sessions) || [];
        const foundSession = sessions.find((s) => String(s.id || '') === sessionId);
        const title = (foundSession && foundSession.title) || '';
        const byId = new Map();
        for (const msg of rawMessages) {
          if (msg && msg.message_id != null) {
            byId.set(msg.message_id, msg);
          }
        }
        let activeChain = rawMessages;
        if (rawMessages.length > 0 && rawMessages[rawMessages.length - 1].message_id != null) {
          const chain = [];
          let cur = rawMessages[rawMessages.length - 1];
          const visited = new Set();
          while (cur && !visited.has(cur.message_id)) {
            visited.add(cur.message_id);
            chain.push(cur);
            cur = cur.parent_id != null ? byId.get(cur.parent_id) : null;
          }
          chain.reverse();
          if (chain.length > 0) activeChain = chain;
        }
        const stripCitePlain = (s) =>
          String(s || '').replace(/[ \\t]*\\[(?:citation|reference):[^\\]]*\\]/g, '');
        const cleanText = (raw) => {
          const text = String(raw || '');
          let out = '';
          let last = 0;
          const fence = new RegExp('\\\\x60{3}[\\\\s\\\\S]*?(?:\\\\x60{3}|$)', 'g');
          let match;
          while ((match = fence.exec(text)) !== null) {
            out += stripCitePlain(text.slice(last, match.index));
            out += match[0];
            last = match.index + match[0].length;
          }
          out += stripCitePlain(text.slice(last));
          return out;
        };
        const messages = activeChain.map((msg) => {
          const role = String(msg.role || '').toUpperCase() === 'USER' ? 'user' : 'assistant';
          const fragments = Array.isArray(msg.fragments) ? msg.fragments : [];
          let thinking = '';
          let thinkingMs = null;
          let text = '';
          const files = [];
          const pushFile = (f) => {
            if (!f) return;
            const name = typeof f === 'string' ? f : (f.file_name || f.name || '');
            if (name && !files.includes(String(name))) files.push(String(name));
          };
          if (role === 'user' && Array.isArray(msg.files)) {
            msg.files.forEach(pushFile);
          }
          for (const frag of fragments) {
            if (!frag || typeof frag !== 'object') continue;
            if (role === 'user' && Array.isArray(frag.files)) {
              frag.files.forEach(pushFile);
            }
            const ftype = String(frag.type || '').toUpperCase();
            if (role === 'user' && ftype === 'FILE') {
              pushFile(frag);
            } else if (role === 'user' && (ftype === 'REQUEST' || !ftype)) {
              text += String(frag.content || '');
            } else if (role === 'assistant') {
              if (ftype === 'THINK') {
                thinking += cleanText(frag.content);
                if (typeof frag.elapsed_secs === 'number' && Number.isFinite(frag.elapsed_secs)) {
                  thinkingMs = Math.max(1, Math.round(frag.elapsed_secs * 1000));
                }
              } else if (ftype === 'RESPONSE') {
                text += cleanText(frag.content);
              }
            }
          }
          return {
            role,
            thinking,
            thinking_ms: thinkingMs,
            text,
            files,
            created_at_ms: Math.round(Number(msg.inserted_at || 0) * 1000),
          };
        });
        return { id: sessionId, title, messages };
      })()
    `);
    if (!loaded || !loaded.id) {
      await emit({ event: 'error', message: 'failed to load DeepSeek session' });
      return;
    }
    await emit({
      event: 'session_loaded',
      id: loaded.id,
      title: loaded.title || null,
      messages: Array.isArray(loaded.messages) ? loaded.messages : [],
    });
    await emit({ event: 'done' });
    return;
  }

  if (ACTION === 'rename_session') {
    if (!TITLE) {
      await emit({ event: 'error', message: 'missing session title' });
      return;
    }
    if (!SESSION_ID) {
      await emit({ event: 'error', message: 'missing session id' });
      return;
    }
    const renamed = await js(`
      (async () => {
        const sessionId = ${JSON.stringify(SESSION_ID)};
        const tokenObj = JSON.parse(localStorage.getItem('userToken') || '{}');
        const token = tokenObj.value || '';
        const res = await fetch('/api/v0/chat_session/update_title', {
          method: 'POST',
          headers: {
            authorization: 'Bearer ' + token,
            'content-type': 'application/json',
          },
          body: JSON.stringify({
            chat_session_id: sessionId,
            title: ${JSON.stringify(TITLE)},
          }),
        });
        return res.ok;
      })()
    `).catch(() => false);
    if (!renamed) {
      await emit({ event: 'error', message: 'DeepSeek rename failed' });
      return;
    }
    await emit({ event: 'done' });
    return;
  }

  if (ACTION === 'delete_session') {
    if (!SESSION_ID) {
      await emit({ event: 'error', message: 'missing session id' });
      return;
    }
    const deleted = await js(`
      (async () => {
        const sessionId = ${JSON.stringify(SESSION_ID)};
        const tokenObj = JSON.parse(localStorage.getItem('userToken') || '{}');
        const token = tokenObj.value || '';
        const res = await fetch('/api/v0/chat_session/delete', {
          method: 'POST',
          headers: {
            authorization: 'Bearer ' + token,
            'content-type': 'application/json',
          },
          body: JSON.stringify({ chat_session_ids: [sessionId] }),
        });
        return res.ok;
      })()
    `).catch(() => false);
    if (!deleted) {
      await emit({ event: 'error', message: 'DeepSeek delete failed' });
      return;
    }
    if (currentUrl.includes(SESSION_ID)) {
      await openOrReuseTab(HOME, { wait: true, timeout: 20 });
    }
    await emit({ event: 'done' });
    return;
  }

  await emit({ event: 'error', message: 'unknown AI Web action: ' + ACTION });
}

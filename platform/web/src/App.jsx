import { useCallback, useEffect, useRef, useState } from 'react';
import { Theme } from '@astryxdesign/core/theme';
import { Button } from '@astryxdesign/core/Button';
import { Markdown } from '@astryxdesign/core/Markdown';
import { themes, defaultThemeSlug } from './astryx-themes';

const API = import.meta.env.VITE_API_URL || 'http://127.0.0.1:7700';

// The server's messages are Converse-format blocks; flatten to chat bubbles.
// Reasoning and tool calls are hidden: each thought is parked on the NEXT
// assistant text bubble, inspectable via right-click. toolResult blocks
// never render.
function flatten(messages) {
  const bubbles = [];
  let pending = [];
  for (const m of messages ?? []) {
    for (const block of m.content ?? []) {
      if (block.reasoningContent) {
        pending.push(block.reasoningContent.reasoningText?.text ?? '(reasoning redacted)');
      } else if (block.toolUse) {
        pending.push(`$ ${block.toolUse.input?.command ?? ''}`);
      } else if (block.text) {
        bubbles.push({
          role: m.role,
          text: block.text,
          thoughts: m.role === 'assistant' ? pending : [],
        });
        pending = [];
      }
    }
  }
  return bubbles;
}

function Bubble({ msg, onContextMenu }) {
  const cls = msg.role === 'user' ? 'bubble bubble--user' : 'bubble bubble--assistant';
  return (
    <div className={cls} onContextMenu={(e) => onContextMenu(e, msg)}>
      {msg.role === 'assistant' ? (
        <Markdown density="compact" contentWidth="100%">{msg.text}</Markdown>
      ) : (
        msg.text
      )}
    </div>
  );
}

function Chat() {
  const [messages, setMessages] = useState([]);
  const [draft, setDraft] = useState('');
  const [typing, setTyping] = useState(false);
  const [ctxMenu, setCtxMenu] = useState(null);
  const scrollRef = useRef(null);

  useEffect(() => {
    if (!ctxMenu) return;
    const close = () => setCtxMenu(null);
    const esc = (e) => e.key === 'Escape' && setCtxMenu(null);
    window.addEventListener('click', close);
    window.addEventListener('keydown', esc);
    window.addEventListener('blur', close);
    return () => {
      window.removeEventListener('click', close);
      window.removeEventListener('keydown', esc);
      window.removeEventListener('blur', close);
    };
  }, [ctxMenu]);

  const onBubbleContext = useCallback((e, msg) => {
    if (msg.role !== 'assistant' || !msg.thoughts?.length) return;
    e.preventDefault();
    setCtxMenu({ x: e.clientX, y: e.clientY, thoughts: msg.thoughts });
  }, []);

  useEffect(() => {
    fetch(`${API}/messages`)
      .then((r) => r.json())
      .then((msgs) => setMessages(flatten(msgs)))
      .catch(() => {});
  }, []);

  useEffect(() => {
    scrollRef.current?.scrollTo({ top: scrollRef.current.scrollHeight });
  }, [messages, typing]);

  const send = useCallback(async () => {
    const text = draft.trim();
    if (!text || typing) return;
    setDraft('');
    setMessages((m) => [...m, { role: 'user', text }]);
    setTyping(true);
    try {
      const res = await fetch(`${API}/chat`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ message: text }),
      });
      const data = await res.json();
      setMessages((m) => [
        ...m,
        { role: 'assistant', text: data.reply ?? data.error ?? '(no reply)', thoughts: data.thoughts },
      ]);
    } catch {
      setMessages((m) => [...m, { role: 'assistant', text: '(server unreachable)' }]);
    }
    setTyping(false);
  }, [draft, typing]);

  return (
    <div className="chat">
      <div className="chat__header">errand</div>
      <div className="chat__scroll" ref={scrollRef}>
        {messages.map((m, i) => <Bubble key={i} msg={m} onContextMenu={onBubbleContext} />)}
        {typing && (
          <div className="chat__typing" aria-label="working">
            <span /><span /><span />
          </div>
        )}
      </div>
      <div className="chat__input">
        <input
          className="chat__field"
          placeholder="ask or send an errand…"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => e.key === 'Enter' && send()}
          autoFocus
        />
        <Button label="Send" onClick={send} />
      </div>
      {ctxMenu && (
        <div className="ctxmenu" style={{ left: ctxMenu.x, top: ctxMenu.y }}>
          <div className="ctxmenu__title">thoughts</div>
          {ctxMenu.thoughts.map((t, i) =>
            t.startsWith('$ ') ? <code key={i}>{t}</code> : <p key={i}>{t}</p>
          )}
        </div>
      )}
    </div>
  );
}

export default function App() {
  return (
    <Theme theme={themes[defaultThemeSlug]}>
      <Chat />
    </Theme>
  );
}

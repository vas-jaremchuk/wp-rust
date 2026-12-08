import { memo, useCallback, useEffect, useRef, useState, type RefObject } from "react";
import {
  ACTION_LABEL,
  POST_TABS,
  categoryTree,
  cleanHtml,
  pageTree,
  parentChoices,
  parentCreatesCycle,
  type EditorButton,
  type PageNode,
  type TermRef,
} from "./model";

export function PostStatusTabs({
  current,
  counts,
  onSelect,
}: {
  current: string;
  counts: Partial<Record<string, number>>;
  onSelect: (status: string) => void;
}) {
  return (
    <ul className="post-tabs">
      {POST_TABS.map((tab) => {
        const selected = tab.id === current;
        const count = counts[tab.id];
        return (
          <li key={tab.id}>
            <button
              type="button"
              className={selected ? "is-active" : undefined}
              aria-selected={selected}
              onClick={() => onSelect(tab.id)}
            >
              {tab.label}
              {typeof count === "number" ? <span className="post-count"> ({count})</span> : null}
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export function PostFilterBar({
  search,
  categoryId = null,
  categories,
  onSearch,
  onCategory,
  searchLabel = "Search posts",
}: {
  search: string;
  categoryId?: number | null;
  categories?: TermRef[];
  onSearch: (search: string) => void;
  onCategory?: (categoryId: number | null) => void;
  searchLabel?: string;
}) {
  const [text, setText] = useState(search);
  useEffect(() => {
    setText(search);
  }, [search]);
  return (
    <form
      className="post-filters"
      onSubmit={(event) => {
        event.preventDefault();
        onSearch(text);
      }}
    >
      <label>
        {searchLabel}
        <input
          value={text}
          onChange={(event) => setText(event.target.value)}
        />
      </label>
      <button type="submit">Search</button>
      {categories && onCategory ? (
        <label>
          Category
          <select
            value={categoryId ?? ""}
            onChange={(event) => {
              const next = event.target.value;
              onCategory(next === "" ? null : Number(next));
            }}
          >
            <option value="">All categories</option>
            {categoryTree(categories).map((term) => (
              <option key={term.id} value={term.id}>
                {`${"\u00a0".repeat(term.depth * 2)}${term.name}`}
              </option>
            ))}
          </select>
        </label>
      ) : null}
    </form>
  );
}

const INDENT = "\u00a0\u00a0\u00a0";

/** Nested page titles in menu order. The pages list indents with the same depth. */
export function PageOutline({ pages }: { pages: PageNode[] }) {
  return (
    <ul className="page-outline">
      {pageTree(pages).map((page) => (
        <li key={page.id} data-depth={page.depth} style={{ paddingLeft: page.depth * 16 }}>
          {page.title}
        </li>
      ))}
    </ul>
  );
}

export function PageTitleText({ depth, title }: { depth: number; title: string }) {
  return (
    <span className="page-title" data-depth={depth} style={depth > 0 ? { paddingLeft: depth * 16 } : undefined}>
      {title}
    </span>
  );
}

/**
 * Parent dropdown. The page and its descendants are not listed.
 * A stored parent that would make the page its own ancestor is rejected in the UI.
 */
export function PageParentSelect({
  pages,
  pageId,
  parentId,
  onChange,
}: {
  pages: PageNode[];
  pageId: number | null;
  parentId: number;
  onChange: (parentId: number) => void;
}) {
  const choices = parentChoices(pages, pageId);
  const allowed = new Set(choices.map((page) => page.id));
  const invalid =
    parentId > 0 &&
    pageId !== null &&
    pageId > 0 &&
    (parentId === pageId || (!allowed.has(parentId) && parentCreatesCycle(pages, pageId, parentId)));
  // A stored parent that is not in this list (trashed, or past the loaded pages) stays
  // selected. Showing "(no parent)" there would save a different parent than the one on screen.
  const retained = parentId > 0 && !allowed.has(parentId) && !invalid;
  const value = parentId > 0 && (allowed.has(parentId) || retained) ? String(parentId) : "";
  return (
    <div className="page-parent">
      <label>
        Parent
        <select
          aria-label="Parent"
          value={value}
          onChange={(event) => {
            const next = event.target.value === "" ? 0 : Number(event.target.value);
            if (pageId !== null && pageId > 0 && parentCreatesCycle(pages, pageId, next)) {
              return;
            }
            onChange(next);
          }}
        >
          <option value="">(no parent)</option>
          {retained ? <option value={parentId}>{`Page ${parentId}`}</option> : null}
          {choices.map((page) => (
            <option key={page.id} value={page.id}>
              {`${INDENT.repeat(page.depth)}${page.title}`}
            </option>
          ))}
        </select>
      </label>
      {invalid ? <p className="login-error">A page cannot be its own ancestor.</p> : null}
    </div>
  );
}

export function PostEditorActions({
  buttons,
  publishLabel,
  pending,
  disabledButtons,
  onAction,
}: {
  buttons: EditorButton[];
  /** Label for the publish button: Publish, Schedule, Save as private, or Save as pending. */
  publishLabel: string;
  pending: boolean;
  /** Buttons that stay disabled while `pending` is false. Trash and delete are left out. */
  disabledButtons?: readonly EditorButton[];
  onAction: (button: EditorButton) => void;
}) {
  if (buttons.length === 0) {
    return null;
  }
  return (
    <div className="post-actions">
      {buttons.map((button) => (
        <button
          key={button}
          type="button"
          className={button === "publish" || button === "update" ? "is-primary" : undefined}
          disabled={pending || disabledButtons?.includes(button) === true}
          onClick={() => onAction(button)}
        >
          {button === "publish" ? publishLabel : ACTION_LABEL[button]}
        </button>
      ))}
    </div>
  );
}

export function CategoryTree({
  terms,
  selected,
  onToggle,
}: {
  terms: TermRef[];
  selected: number[];
  onToggle: (id: number) => void;
}) {
  const rows = categoryTree(terms);
  if (rows.length === 0) {
    return <p className="post-muted">No categories yet.</p>;
  }
  return (
    <ul className="category-tree">
      {rows.map((term) => (
        <li key={term.id} style={{ marginLeft: `${term.depth * 16}px` }}>
          <label>
            <input
              type="checkbox"
              checked={selected.includes(term.id)}
              onChange={() => onToggle(term.id)}
            />
            {term.name}
          </label>
        </li>
      ))}
    </ul>
  );
}

export function TagTokens({
  tags,
  onRemove,
  onAdd,
}: {
  tags: { id: number; name: string }[];
  onRemove: (id: number) => void;
  onAdd: (name: string) => void;
}) {
  const [text, setText] = useState("");
  const add = () => {
    const name = text.trim();
    if (!name) {
      return;
    }
    onAdd(name);
    setText("");
  };
  return (
    <div className="tag-tokens">
      <ul>
        {tags.map((tag) => (
          <li key={tag.id}>
            {tag.name}
            <button type="button" aria-label={`Remove ${tag.name}`} onClick={() => onRemove(tag.id)}>
              ×
            </button>
          </li>
        ))}
      </ul>
      <input
        value={text}
        placeholder="Add a tag"
        aria-label="Add a tag"
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter" || event.key === ",") {
            event.preventDefault();
            add();
          }
        }}
      />
      <button type="button" onClick={add}>
        Add
      </button>
    </div>
  );
}

export function MediaChoices({
  items,
  selected,
  onSelect,
  onClear,
}: {
  items: { id: number; title: string; sourceUrl: string }[];
  selected: number;
  onSelect: (id: number) => void;
  onClear: () => void;
}) {
  return (
    <div className="media-choices">
      {selected > 0 ? (
        <button type="button" onClick={onClear}>
          Remove featured image
        </button>
      ) : (
        <p className="post-muted">No featured image.</p>
      )}
      {items.length === 0 ? <p className="post-muted">No media yet.</p> : null}
      <ul>
        {items.map((item) => (
          <li key={item.id}>
            <button
              type="button"
              className={item.id === selected ? "is-selected" : undefined}
              onClick={() => onSelect(item.id)}
            >
              {item.sourceUrl ? <img src={item.sourceUrl} alt="" /> : null}
              {item.title || `Media ${item.id}`}
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

export function HtmlEditor({
  value,
  revision,
  onChange,
}: {
  value: string;
  /** Changes when another post is loaded. Typing does not change it, so the field is not rewritten. */
  revision: string;
  onChange: (html: string, dirty: boolean) => void;
}) {
  const [source, setSource] = useState(false);
  const [sourceText, setSourceText] = useState(value);
  const box = useRef<HTMLDivElement>(null);
  const writing = useRef(false);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  const writeVisual = (html: string) => {
    if (!box.current) {
      return;
    }
    writing.current = true;
    box.current.innerHTML = html;
    writing.current = false;
  };

  useEffect(() => {
    setSourceText(value);
    writeVisual(value);
    // `value` is read only when the loaded post changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [revision]);

  useEffect(() => {
    if (source) {
      return;
    }
    writeVisual(sourceText);
    // Returning from the HTML view applies the source text once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [source]);

  const publishVisual = useCallback(() => {
    if (writing.current || !box.current) {
      return;
    }
    const html = cleanHtml(box.current.innerHTML);
    setSourceText(html);
    onChangeRef.current(html, true);
  }, []);

  const run = (command: string, arg?: string) => {
    if (source || typeof document === "undefined") {
      return;
    }
    box.current?.focus();
    document.execCommand(command, false, arg);
    publishVisual();
  };

  return (
    <div className="html-editor" data-raw={value}>
      <div className="html-toolbar">
        <button type="button" onMouseDown={(event) => event.preventDefault()} onClick={() => run("bold")}>
          Bold
        </button>
        <button type="button" onMouseDown={(event) => event.preventDefault()} onClick={() => run("italic")}>
          Italic
        </button>
        <button type="button" onMouseDown={(event) => event.preventDefault()} onClick={() => run("insertUnorderedList")}>
          List
        </button>
        <button
          type="button"
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => {
            const href = typeof window === "undefined" ? null : window.prompt("Link URL");
            if (href) {
              run("createLink", href);
            }
          }}
        >
          Link
        </button>
        <button
          type="button"
          className={source ? "is-active" : undefined}
          onClick={() => {
            if (!source) {
              setSourceText(value);
            }
            setSource((mode) => !mode);
          }}
        >
          {source ? "Visual" : "HTML"}
        </button>
      </div>
      {source ? (
        <textarea
          aria-label="HTML source"
          value={sourceText}
          onChange={(event) => {
            setSourceText(event.target.value);
            onChange(event.target.value, true);
          }}
        />
      ) : (
        <VisualBox boxRef={box} onInput={publishVisual} />
      )}
    </div>
  );
}

const VisualBox = memo(function VisualBox({
  boxRef,
  onInput,
}: {
  boxRef: RefObject<HTMLDivElement | null>;
  onInput: () => void;
}) {
  return (
    <div
      ref={boxRef}
      className="html-visual"
      contentEditable
      role="textbox"
      aria-label="Content"
      aria-multiline="true"
      suppressContentEditableWarning
      onInput={onInput}
    />
  );
});

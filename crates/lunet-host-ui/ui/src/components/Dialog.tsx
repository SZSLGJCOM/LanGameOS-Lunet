import { useEffect, useId, useRef, type ReactNode } from "react";
import { X } from "lucide-react";

export function Dialog({ title, onCancel, children, locked = false }: {
  title: string;
  onCancel: () => void;
  children: ReactNode;
  locked?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);

  return (
    <dialog ref={ref} className="dialog" aria-labelledby={heading} onCancel={(e) => locked ? e.preventDefault() : onCancel()}>
      <div className="dialog-heading">
        <h2 id={heading}>{title}</h2>
        <button className="window-close" type="button" aria-label="关闭对话框" disabled={locked} onClick={onCancel}>
          <X aria-hidden="true" />
        </button>
      </div>
      {children}
    </dialog>
  );
}

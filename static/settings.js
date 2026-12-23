document.addEventListener('click', async (event) => {
    const replyButton = event.target.closest('.comment-reply-button');
    if (replyButton) {
        const card = replyButton.closest('.comment-card');
        const form = card?.querySelector('.comment-reply-form');
        if (!card || !form) return;

        const isReplying = card.classList.toggle('is-replying');
        replyButton.setAttribute('aria-expanded', String(isReplying));
        if (isReplying) form.querySelector('textarea')?.focus();
        return;
    }

    const editButton = event.target.closest('.comment-edit-button');
    if (editButton) {
        const card = editButton.closest('.comment-card');
        const form = card?.querySelector('.comment-edit-form');
        if (!card || !form) return;

        const isEditing = card.classList.toggle('is-editing');
        editButton.setAttribute('aria-expanded', String(isEditing));
        if (isEditing) form.querySelector('textarea')?.focus();
        return;
    }

    const cancelButton = event.target.closest('.comment-cancel-button');
    if (cancelButton) {
        const card = cancelButton.closest('.comment-card');
        const editButton = card?.querySelector('.comment-edit-button');
        const replyButton = card?.querySelector('.comment-reply-button');
        card?.classList.remove('is-editing');
        card?.classList.remove('is-replying');
        editButton?.setAttribute('aria-expanded', 'false');
        replyButton?.setAttribute('aria-expanded', 'false');
        return;
    }

    const button = event.target.closest('[data-copy-target]');
    if (!button) return;

    const target = document.getElementById(button.dataset.copyTarget);
    if (!target || !navigator.clipboard) return;

    await navigator.clipboard.writeText(target.textContent.trim());
    const original = button.textContent;
    button.textContent = 'Copied';
    setTimeout(() => { button.textContent = original; }, 1500);
});

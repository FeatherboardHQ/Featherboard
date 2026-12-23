const { test, expect } = require('@playwright/test');

test('admin can create, vote on, and comment on an idea', async ({ page }) => {
  const title = `Admin feedback ${Date.now()}`;

  await page.goto('/acme-e2e/ideas/new');

  await page.getByLabel('Title').fill(title);
  await page
    .getByLabel('Description')
    .fill('Testing the authenticated idea workflow.');
  await page.getByRole('button', { name: 'Submit' }).click();

  await expect(page).toHaveURL(/\/acme-e2e\/ideas\/\d+$/);
  await expect(page.getByRole('heading', { name: title })).toBeVisible();

  await page.goto('/acme-e2e');
  await page.getByRole('link', { name: title }).click();
  await expect(page).toHaveURL(/\/acme-e2e\/ideas\/\d+$/);

  const voteButton = page.locator('.vote-btn');
  await expect(voteButton).toBeVisible();
  await voteButton.click();
  await expect(voteButton).toHaveClass(/voted/);

  await page.getByLabel('Comment').fill('This would be very useful.');
  await page.getByRole('button', { name: 'Comment' }).click();
  await expect(
    page.locator('.comment-body').filter({ hasText: 'This would be very useful.' }),
  ).toBeVisible();

  const comment = page.locator('.comment-card').filter({
    hasText: 'This would be very useful.',
  });
  await comment.getByRole('button', { name: 'Edit' }).click();
  await expect(comment.locator('.comment-body')).toBeHidden();
  await expect(comment.getByRole('textbox', { name: 'Edit comment' })).toBeVisible();
  await comment
    .getByRole('textbox', { name: 'Edit comment' })
    .fill('This has been edited in place.');
  await comment.getByRole('button', { name: 'Save changes' }).click();
  await expect(
    page.locator('.comment-body').filter({ hasText: 'This has been edited in place.' }),
  ).toBeVisible();

  const editedComment = page.locator('.comment-card').filter({
    hasText: 'This has been edited in place.',
  });
  page.once('dialog', (dialog) => dialog.accept());
  await editedComment.getByRole('button', { name: 'Delete' }).click();
  await expect(editedComment).toHaveCount(0);
});

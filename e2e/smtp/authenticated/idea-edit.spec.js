const { test, expect } = require('@playwright/test');
const { createIdea } = require('../../helpers');

test('admin edits an idea they authored', async ({ page }) => {
    const title = `Edit idea ${Date.now()}`;

    await createIdea(page, {
        orgSlug: 'acme-e2e',
        title,
        description: 'This idea will be edited.',
    });
    await page.getByRole('link', { name: 'Edit idea' }).click();

    await expect(page).toHaveURL(/\/acme-e2e\/ideas\/\d+\/edit$/);

    const titleEdited = `${title} Edited`;
    await page.getByLabel('Title').fill(titleEdited);
    await page.getByLabel('Description').fill('This idea was edited successfully.');

    await page.getByRole('button', { name: 'Submit' }).click();

    await expect(page).toHaveURL(/\/acme-e2e\/ideas\/\d+$/);
    await expect(page.getByRole('heading', { name: titleEdited })).toBeVisible();
    await expect(
        page.getByText('This idea was edited successfully.'),
    ).toBeVisible();
});

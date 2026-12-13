const {test, expect} = require('@playwright/test');
const {waitForMagicLink} = require('../../helpers');

test('GitHub login is visible when configured', async ({page}) => {
    await page.goto('/acme-e2e/login');

    const loginButtonNone = page.getByRole('link', {
        name: 'Continue with GitHub',
    });

    await expect(loginButtonNone).not.toBeVisible();

    await page.goto('/acme-e2e/settings/site');

    const githubForm = page.locator(
        'form[action$="/settings/site/github"]',
    );

    await githubForm
        .locator('input[name="github_client_id"]')
        .fill('test-github-client-id');

    await githubForm
        .locator('input[name="github_client_secret"]')
        .fill('test-github-client-secret');

    await githubForm.getByRole('button', { name: 'Save' }).click();

    await page.goto('/acme-e2e/logout');
    await page.goto('/acme-e2e/login');

    const loginButton = page.getByRole('link', {
        name: 'Continue with GitHub',
    });

    await expect(loginButton).toBeVisible();
    await expect(loginButton).toHaveAttribute(
        'href',
        '/acme-e2e/auth/github',
    );

    // Restore the shared admin session for the authenticated tests that run
    // after this one. Logging out mutates the server-side session, not just
    // this browser context.
    await page.getByLabel('Email address').fill('admin@example.com');
    await page
        .getByRole('button', {name: 'Send me a sign-in link'})
        .click();

    const magicLink = await waitForMagicLink(
        expect,
        /http:\/\/127\.0\.0\.1:3101\/acme-e2e\/login\/check-email\/[a-zA-Z0-9-]+/,
    );

    await page.goto(magicLink);
    await expect(page.getByLabel('Account menu')).toBeVisible();
});

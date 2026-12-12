const {test, expect} = require('@playwright/test');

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
});

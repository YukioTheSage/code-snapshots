import { classifyArchitecturalLayer } from '../architecturalLayer';
import { ResultManager } from '../resultManager';
import { EnhancedSemanticSearchOptions } from '../../types/enhancedSearch';
import {
  makeResult,
  options,
  processedQuery,
} from '../../__tests__/rankingFixtures';

describe('classifyArchitecturalLayer', () => {
  it.each([
    ['src/ui/controllers/userController.ts', 'presentation'],
    ['src/routes/userRoutes.ts', 'presentation'],
    ['src/services/userService.ts', 'business'],
    ['src/repositories/userRepository.ts', 'data'],
    ['src/models/user.ts', 'domain'],
    ['src/entities/order.ts', 'domain'],
    ['src/utils/format.ts', 'utility'],
    ['src/services/__tests__/userService.test.ts', 'test'],
    ['src/services/__tests__/helpers.ts', 'test'],
    ['src/config/settings.ts', 'configuration'],
    // Segment aware, not substring aware: "apiary" is not an "api".
    ['src/apiary/hive.ts', 'unknown'],
    ['README', 'unknown'],
    // The tokenizer splits on `_`, so `__mocks__` arrives as the token
    // `mocks`; without that token a mock directory was not a test directory.
    ['src/__mocks__/api.ts', 'test'],
    ['src/services/__mocks__/api.ts', 'test'],
    // The segment-aware set's `/domain/` -> "business" mapping: the token wins
    // over the layer the word names.
    ['src/domain/order.ts', 'business'],
    // The tokenizer splits on `-`, so a hyphenated `api` is a whole token.
    ['src/api-client.ts', 'presentation'],
  ])('classifies %s as %s', (filePath, expected) => {
    expect(classifyArchitecturalLayer(filePath)).toBe(expected);
  });

  it('treats a backslash path like a forward-slash path', () => {
    expect(classifyArchitecturalLayer('src\\services\\userService.ts')).toBe(
      'business',
    );
  });
});

describe('the result manager', () => {
  it('returns domain for a model path', async () => {
    const manager = new ResultManager();

    const { results } = await manager.processResults(
      [makeResult('src/models/user.ts', 0.9)],
      processedQuery,
      { ...options, limit: 10 } as EnhancedSemanticSearchOptions,
    );

    expect(results[0].enhancedMetadata.architecturalLayer).toBe('domain');
  });
});

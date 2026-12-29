use std::collections::HashSet;

use brighton_display::gl::IOS3_GL_EXECUTOR;

#[test]
fn slot_table_follows_the_executor_numbering() {
    let table = IOS3_GL_EXECUTOR;
    assert_eq!(table.len(), 822);
    // glBindTexture, glClear and glDrawElements keep their numbers, the fixed
    // point and draw texture calls moved up.
    assert_eq!(table[5], 5);
    assert_eq!(table[10], 10);
    assert_eq!(table[67], 67);
    // slot 761 is glAlphaFuncx on 7C145, which the executor numbers 840.
    assert_eq!(table[761], 840);
    assert!(table.iter().all(|&slot| slot >= -1 && slot < 914));
    let used: Vec<i16> = table.iter().copied().filter(|&slot| slot >= 0).collect();
    let unique: HashSet<i16> = used.iter().copied().collect();
    assert_eq!(unique.len(), used.len());
}
